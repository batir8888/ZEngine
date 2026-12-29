//! Multiplayer Play Mode. The editor owns the child handles, never infers membership from a project-wide PID list.

use std::net::{TcpListener, UdpSocket};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;
use zengine_core::{Guid, Json, base64};
use zengine_math::Vec2;
use zengine_remote::{CliError, CliResult, Client, Kind, Report, err};
use zengine_script::{HOST_SCRIPT_PLATFORM, player_script_dir, set_script_role};

use crate::EditorApp;
use crate::form::Form;

const TITLE: &str = "Multiplayer Play Mode";

struct Instance {
    index: u8,
    session: String,
    log: PathBuf,
    child: Child,
}

impl Instance {
    fn running(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(Some(_)))
    }

    fn stop(&mut self) -> CliResult<()> {
        if !self.running() {
            return Ok(());
        }
        let root = self.log.parent().unwrap().parent().unwrap();
        if let Some(c) = Client::find_session(root, "player", Some(&self.session), Duration::from_secs(1))
            && c.discovery.pid == self.child.id()
            && c.call("player.quit", json!({})).is_ok()
        {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if !self.running() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        // The player may still be starting or stuck. Only terminate the exact child that we launched.
        self.child
            .kill()
            .or_else(|e| if self.running() { Err(e) } else { Ok(()) })
            .and_then(|_| self.child.wait())
            .map_err(|e| CliError::new(Kind::RunFailed, format!("Could not stop {}: {e}", self.session)))?;
        Ok(())
    }
}

pub(crate) struct State {
    pub(crate) open: bool,
    players: i32,
    headless: bool,
    peer_hosted: bool,
    port: u16,
    instances: Vec<Instance>,
    error: String,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            players: 2,
            headless: false,
            peer_hosted: false,
            port: 0,
            instances: vec![],
            error: String::new(),
        }
    }
}

impl State {
    fn stop_all(&mut self) -> CliResult<()> {
        let mut result = Ok(());
        for child in self.instances.iter_mut().rev() {
            if let Err(e) = child.stop() {
                result = Err(e);
            }
        }
        result
    }

    pub(crate) fn shutdown(&mut self) {
        if let Err(e) = self.stop_all() {
            zengine_core::log_error!("{}", e.message);
        }
    }

    fn report(&mut self) -> Report {
        let mut active = false;
        let mut rows = vec![];
        for child in &mut self.instances {
            let running = child.running();
            active |= running;
            rows.push(json!({"player": child.index, "role": if child.index == 0 {
                if self.peer_hosted { "coordinator" } else { "server" }
            } else { "client" }, "running":running, "pid":child.child.id(), "session":child.session, "log":child.log}));
        }
        Report::new(json!({"running":active, "port":self.port, "headless":self.headless,
            "peerHosted":self.peer_hosted, "instances":rows}))
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl EditorApp {
    pub(crate) fn multiplayer_command(&mut self, name: &str, params: &Json) -> CliResult<Report> {
        match name {
            "multiplayer.start" => {
                let players = if params["players"].is_null() { 2 } else { params["players"].as_u64().unwrap_or(0) };
                let port = if params["port"].is_null() { 0 } else { params["port"].as_u64().unwrap_or(u64::MAX) };
                if !(1..=8).contains(&players) || port > u16::MAX as u64 {
                    return err(Kind::Usage, "Expected 1-8 players and port 0-65535");
                }
                self.start_multiplayer(
                    players as u8,
                    params["headless"] == true,
                    params["peerHosted"] == true,
                    port as u16,
                )?;
            }
            "multiplayer.stop" if !params["player"].is_null() => {
                let index = params["player"].as_u64().unwrap_or(0);
                let Some(instance) =
                    self.multiplayer.instances.iter_mut().find(|i| index != 0 && index == u64::from(i.index))
                else {
                    return err(Kind::NotFound, "No such virtual player in this group");
                };
                instance.stop()?;
            }
            "multiplayer.stop" => self.multiplayer.stop_all()?,
            "multiplayer.status" => {}
            _ => return err(Kind::Usage, "Unknown multiplayer command"),
        }
        Ok(self.multiplayer.report())
    }

    fn start_multiplayer(&mut self, players: u8, headless: bool, peer_hosted: bool, port: u16) -> CliResult<()> {
        if self.multiplayer.instances.iter_mut().any(Instance::running) {
            return err(Kind::AlreadyExists, "Stop the current multiplayer group first");
        }
        if !self.has_project || !self.editing() || self.stage.active {
            return err(Kind::Usage, "Open a project scene in Edit Mode first");
        }
        let scene = self.scene().path.clone();
        if scene.is_empty() || self.engine.scene_dirty() {
            return err(Kind::UnsavedChanges, "Save the current scene before starting virtual players");
        }
        let exe = self.exe_dir.join(format!("zengine-player{}", std::env::consts::EXE_SUFFIX));
        if !exe.is_file() {
            return err(Kind::ToolMissing, format!("Missing {}", exe.display()));
        }
        self.engine.wait_script_rebuild();
        let root = &self.project_root;
        for server in [true, false] {
            let mut defines = self.engine.settings().scripting_define_list();
            set_script_role(&mut defines, server);
            let dir = player_script_dir(root, server);
            if let Err(e) = self.engine.scripts().compile_project(root, &dir, HOST_SCRIPT_PLATFORM, &defines) {
                let role = if server { "server" } else { "client" };
                return err(Kind::CompileErrors, format!("Cannot compile {role}: {e}"));
            }
        }

        let bind = || -> std::io::Result<u16> {
            let udp = UdpSocket::bind(("127.0.0.1", port))?;
            let port = udp.local_addr()?.port();
            if peer_hosted {
                TcpListener::bind(("127.0.0.1", port))?;
            }
            Ok(port)
        };
        let port = bind().map_err(|e| CliError::new(Kind::RunFailed, format!("Cannot reserve a game port: {e}")))?;
        let mut key = Vec::new();
        for _ in 0..2 {
            let g = Guid::generate();
            key.extend(g.hi.to_le_bytes());
            key.extend(g.lo.to_le_bytes());
        }
        let key = base64::encode(&key);
        let prefix = format!("mp-{}", Guid::generate());
        let group = &mut self.multiplayer;
        group.instances.clear();
        group.players = players.into();
        group.headless = headless;
        group.peer_hosted = peer_hosted;
        group.port = port;
        for index in 0..=players {
            let session = format!("{prefix}-{index}");
            let role = if index == 0 { "server" } else { "player" };
            let log = root.join("Logs").join(format!("{role}.{session}.log"));
            let mut command = Command::new(&exe);
            command
                .arg("--project")
                .arg(root)
                .arg("--scene")
                .arg(&scene)
                .arg("--remote")
                .arg("--session")
                .arg(&session)
                .arg("--log-file")
                .arg(&log)
                .env("ZENGINE_MULTIPLAYER_MODE", if peer_hosted { "peer" } else { "dedicated" })
                .env("ZENGINE_MULTIPLAYER_PLAYER", index.to_string())
                .env("ZENGINE_MULTIPLAYER_COUNT", players.to_string())
                .env("ZENGINE_MULTIPLAYER_PORT", port.to_string())
                .env("ZENGINE_MULTIPLAYER_KEY", &key)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if index == 0 {
                command.args(["--server", "--tickrate", "60"]);
            } else {
                command.args(["--width", "800", "--height", "450", "--fps", "60", "--fullscreen-mode", "windowed"]);
                if headless {
                    command.args(["--headless", "--no-audio"]);
                }
            }
            match command.spawn() {
                Ok(child) => group.instances.push(Instance { index, session, log, child }),
                Err(e) => {
                    group.stop_all()?;
                    return err(Kind::RunFailed, format!("Could not start {session}: {e}"));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn draw_multiplayer(&mut self) {
        self.dock_window(
            TITLE,
            Vec2::new(490.0, 360.0),
            |a| &mut a.multiplayer.open,
            |app| {
                app.toolkit_window(TITLE, |f, _| Self::multiplayer_form(f), None, 0.0, 0.0);
            },
        );
    }

    fn multiplayer_ui_command(&mut self, name: &str, params: Json) {
        self.multiplayer.error = self.multiplayer_command(name, &params).err().map(|e| e.message).unwrap_or_default();
    }

    fn multiplayer_form(f: &mut Form<Self>) {
        f.begin_scroll("");
        f.rebuilding(|a| {
            let mut state = a.multiplayer.error.clone();
            for i in &mut a.multiplayer.instances {
                state.push_str(&format!("/{}:{}", i.child.id(), i.running()));
            }
            state
        }, |f, a| {
            let group = &mut a.multiplayer;
            if !group.error.is_empty() { f.note(&group.error); }
            if group.instances.iter_mut().any(Instance::running) {
                f.header(&format!("Local match   •   127.0.0.1:{}", group.port));
                f.btn("Stop group", |a| a.multiplayer_ui_command("multiplayer.stop", json!({})), "");
            } else {
                f.header("Local match");
                f.note("Runs the saved scene in separate player processes.");
                f.int_at("Virtual players", |a| &mut a.multiplayer.players, 1, 8);
                f.bool_at("Headless clients", |a| &mut a.multiplayer.headless);
                f.bool_at("Player host + match service", |a| &mut a.multiplayer.peer_hosted);
                f.btn("Start group", |a| a.multiplayer_ui_command("multiplayer.start", json!({
                    "players":a.multiplayer.players, "headless":a.multiplayer.headless, "peerHosted":a.multiplayer.peer_hosted
                })), "primary");
            }
            for i in &mut group.instances {
                let index = i.index;
                let label = if index == 0 {
                    if group.peer_hosted { "Match service".into() } else { "Server".into() }
                } else { format!("Player {index}") };
                let running = i.running();
                f.begin_row("");
                f.text(&format!("{label}    •    {}", if running { format!("PID {}", i.child.id()) } else { "Stopped".into() }), "grow");
                if index > 0 && running {
                    f.btn("Stop", move |a| a.multiplayer_ui_command("multiplayer.stop", json!({"player":index})), "");
                }
                f.end();
                f.note(&i.session);
            }
        }, "");
        f.end();
    }
}
