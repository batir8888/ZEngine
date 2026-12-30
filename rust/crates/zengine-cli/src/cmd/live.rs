//! The running editor: its control server (`Temp/ZEngineRemote.json`, JSON-RPC on 127.0.0.1) and the commands that
//! drive it (`zengine editor ...`, `play ...`, `profile ...`), and the rule for the commands that work both on files
//! and live ([`run_method`]):
//!
//! - reads use the files, or the editor with `--live` (it sees unsaved changes);
//! - writes while an editor has the project open go through its server, else fail with `PROJECT_LOCKED`, so the
//!   CLI and the editor never overwrite each other's files.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;
use zengine_core::Json;
use zengine_remote::methods;
use zengine_remote::ops;
use zengine_remote::{Client, discovery};

use crate::cli::{AgentCmd, EditorCmd, EditorView, Global, LeaseCmd, PlayCmd, PlayerCmd, ProfileCmd};
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::{Out, Report};
use crate::project;
use crate::spawn::{self, Tool};

/// How long one call may take (`--timeout`).
fn call_timeout(g: &Global) -> Duration {
    Duration::from_secs(g.timeout.unwrap_or(120))
}

/// How long `--wait` waits (`--timeout`).
fn wait_timeout(g: &Global, default: u64) -> Duration {
    Duration::from_secs(g.timeout.unwrap_or(default))
}

/// Optional player session name from `--session` / `ZENGINE_SESSION`.
fn opt_session(g: &Global) -> Option<String> {
    g.session.as_deref().and_then(discovery::sanitize_session)
}

/// A packaged player publishes discovery data next to game.pak, without an editable project.
/// Only accept an explicit package path for player control, never for offline or editor commands.
fn control_root(g: &Global, player: bool) -> CliResult<PathBuf> {
    if player
        && let Some(root) = &g.project
        && root.join("game.pak").is_file()
    {
        return std::path::absolute(root).map_err(|e| CliError::new(Kind::Internal, e.to_string()));
    }
    project::find(g.project.as_deref())
}

/// Attaches `--agent` / `ZENGINE_AGENT` and `--if-match-rev` / `ZENGINE_IF_MATCH_REV` to a client.
fn with_meta(c: Client, g: &Global) -> Client {
    let agent = g.agent.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    c.with_agent(agent).with_if_match_rev(g.if_match_rev)
}

/// The control server of the game started with `zengine run --remote` (respects `--session` / `ZENGINE_SESSION`).
pub fn game_client(g: &Global, root: &Path) -> CliResult<Client> {
    let session = opt_session(g);
    let c = Client::find_session(root, "player", session.as_deref(), call_timeout(g)).ok_or_else(|| {
        let suffix = match &session {
            Some(s) => format!(" for session '{s}'"),
            None => String::new(),
        };
        CliError::new(
            Kind::Unreachable,
            format!(
                "No game with a control server is running for this project{suffix}; start one with `zengine run --remote`"
            ),
        )
    })?;
    Ok(with_meta(c, g))
}

/// The control server of the project's editor (with `--game`: of the running game).
pub fn client(g: &Global, root: &Path) -> CliResult<Client> {
    if g.game {
        return game_client(g, root);
    }
    if let Some(c) = Client::find(root, call_timeout(g)) {
        return Ok(with_meta(c, g));
    }
    match project::editor_pid(root) {
        Some(pid) => err(
            Kind::RemoteDisabled,
            format!(
                "The project is open in an editor{} whose control server is off: restart it with \
                 `zengine editor start` (or --remote), or enable Preferences > Allow local agents",
                if pid != 0 { format!(" (process {pid})") } else { String::new() }
            ),
        ),
        None => err(
            Kind::Unreachable,
            "No editor is running for this project; start one with `zengine editor start [--headless]`",
        ),
    }
}

/// Calls the editor; marks the data as live.
fn live_call(c: &Client, method: &str, params: Json) -> CliResult<Report> {
    let mut r = c.call(method, params)?;
    if let Json::Object(m) = &mut r.data {
        m.insert("live".into(), json!(true));
    }
    Ok(r)
}

/// Calls the running editor directly (for live-only commands such as `model pbr-sheet`).
pub fn run_live(g: &Global, method: &str, params: Json) -> CliResult<Report> {
    let root = project::find(g.project.as_deref())?;
    live_call(&client(g, &root)?, method, params)
}

/// Runs a scene, prefab, asset or project method on the files, or through the running editor (see the module docs).
pub fn run_method(g: &Global, method: &str, mut params: Json) -> CliResult<Report> {
    let m = methods::find(method).expect("a method of the registry");
    let root = control_root(g, g.game)?;
    let dry_run = params.get("dryRun").and_then(Json::as_bool).unwrap_or(false);
    let takes_play_mode = m.params.iter().any(|p| p.name == "playMode");
    if g.game {
        return live_call(&game_client(g, &root)?, method, params);
    }
    if g.live {
        let c = client(g, &root)?;
        if takes_play_mode {
            // Asked for explicitly: the change may land in the playing scene.
            params["playMode"] = json!(true);
        }
        return live_call(&c, method, params);
    }
    if m.mutates
        && !dry_run
        && let Some(pid) = project::editor_pid(&root)
    {
        let Some(c) = Client::find(&root, call_timeout(g)) else {
            return err(
                Kind::ProjectLocked,
                format!(
                    "The project is open in an editor{} whose control server is off; close it, or start it with \
                     --remote (`zengine editor start`) or enable Preferences > Allow local agents, and the change \
                     goes through the editor",
                    if pid != 0 { format!(" (process {pid})") } else { String::new() }
                ),
            );
        };
        let c = with_meta(c, g);
        let mut r = live_call(&c, method, params)?;
        r.warnings.push(format!(
            "The project is open in the editor (process {}): the change was made there{}",
            c.discovery.pid,
            if r.data.get("saved") == Some(&json!(false)) {
                " and is not saved yet (`zengine editor save`)"
            } else {
                ""
            }
        ));
        return Ok(r);
    }
    ops::run_offline(&root, method, &params)
}

/// Runs a method on the project's C# code (`scripts compile/eval`, `cmd ...`, `schema script/api`): in the running
/// editor with `--live`, or whenever one has the project open (with its control server on; else `PROJECT_LOCKED`),
/// otherwise in a hidden editor started for this call ([`super::batch::rpc`]).
pub fn run_scripts_method(g: &Global, method: &str, params: Json, out: &Out) -> CliResult<Report> {
    let root = project::find(g.project.as_deref())?;
    if g.live {
        let c = client(g, &root)?;
        return live_call(&c, method, params);
    }
    if let Some(pid) = project::editor_pid(&root) {
        let Some(c) = Client::find(&root, call_timeout(g)) else {
            return err(
                Kind::ProjectLocked,
                format!(
                    "The project is open in an editor{} whose control server is off; close it, or start it with \
                     --remote (`zengine editor start`) or enable Preferences > Allow local agents, and the command \
                     runs in that editor",
                    if pid != 0 { format!(" (process {pid})") } else { String::new() }
                ),
            );
        };
        let c = with_meta(c, g);
        out.progress(&format!("Running {method} in the open editor (process {})", c.discovery.pid));
        return live_call(&c, method, params);
    }
    super::batch::rpc(g, &root, method, &params, out)
}

/// Waits until the editor answers `editor.status` with `ready` (or only answers, `ready_too` false).
fn wait_status(root: &Path, pid: Option<u32>, ready_too: bool, deadline: Instant) -> CliResult<(Client, Report)> {
    let mut last = String::from("no control server yet");
    loop {
        if let Some(d) = discovery::find(root)
            && pid.is_none_or(|p| p == d.pid)
        {
            let c = Client::new(d, Duration::from_secs(10));
            match c.call("editor.status", json!({})) {
                Ok(st) if !ready_too || st.data["ready"] == true => return Ok((c, st)),
                Ok(st) => last = format!("compile state {}", st.data["compileState"]),
                Err(e) => last = e.message,
            }
        }
        if Instant::now() > deadline {
            return err(Kind::Timeout, format!("The editor was not ready in time ({last})"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn status_text(d: &Json) -> String {
    let mut s = format!(
        "Editor (process {}) on {}: {}, scripts {}, {} mode",
        d["pid"],
        d["project"].as_str().unwrap_or("?"),
        if d["ready"] == true { "ready" } else { "starting" },
        d["compileState"].as_str().unwrap_or("?"),
        d["playMode"].as_str().unwrap_or("edit"),
    );
    if let Some(sc) = d["openScene"].as_str() {
        s += &format!("\n  scene: {sc}{}", if d["dirty"] == true { " (unsaved changes)" } else { "" });
    }
    if let Some(dl) = d["dialog"].as_str() {
        s += &format!("\n  waiting on the {dl} dialog");
    }
    s.extend(d["diagnostics"].as_array().into_iter().flatten().map(|x| {
        format!(
            "\n  {}({},{}): {} {}: {}",
            x["file"].as_str().unwrap_or(""),
            x["line"],
            x["col"],
            x["severity"].as_str().unwrap_or(""),
            x["id"].as_str().unwrap_or(""),
            x["message"].as_str().unwrap_or("")
        )
    }));
    s
}

/// `editor.status` data with the server facts.
fn status_report(c: &Client, mut st: Report) -> Report {
    if let Json::Object(m) = &mut st.data {
        m.insert("running".into(), json!(true));
        m.insert("server".into(), json!({"port": c.discovery.port, "pid": c.discovery.pid}));
    }
    let human = status_text(&st.data);
    st.human(human)
}

// ------------------------------------------------------------------------------------------------ editor

pub fn editor(g: &Global, e: &EditorCmd, out: &Out) -> CliResult<Report> {
    let root = || project::find(g.project.as_deref());
    match e {
        EditorCmd::Script { .. } => super::batch::editor(g, e, out),
        EditorCmd::Start { headless, scene, wait, port } => {
            start(g, &root()?, *headless, scene.as_deref(), *wait, *port)
        }
        EditorCmd::Status { wait } => {
            let root = root()?;
            if *wait {
                let (c, st) = wait_status(&root, None, true, Instant::now() + wait_timeout(g, 300))?;
                return Ok(status_report(&c, st));
            }
            match Client::find(&root, call_timeout(g)) {
                Some(c) => Ok(status_report(&c, c.call("editor.status", json!({}))?)),
                None => {
                    let pid = project::editor_pid(&root);
                    let human = match pid {
                        Some(p) => format!("An editor (process {p}) has the project open; its control server is off"),
                        None => "No editor is running for this project".into(),
                    };
                    Ok(Report::new(json!({"running": pid.is_some(), "server": null, "pid": pid})).human(human))
                }
            }
        }
        EditorCmd::Stop { save, force } => stop(g, &root()?, *save, *force),
        EditorCmd::Logs { follow, level, since, limit } => {
            logs(g, out, &root()?, *follow, level.as_deref(), *since, *limit)
        }
        EditorCmd::Screenshot { out: file, view } => {
            let path = std::path::absolute(file).unwrap_or_else(|_| file.clone());
            let view = view.map(|v| match v {
                EditorView::Scene => "scene",
                EditorView::Game => "game",
            });
            client(g, &root()?)?.call("editor.screenshot", json!({"path": path.display().to_string(), "view": view}))
        }
        EditorCmd::Command { command } => client(g, &root()?)?.call("editor.command", json!({"command": command})),
        EditorCmd::Undo { scene } => {
            let mut p = serde_json::Map::new();
            if let Some(s) = scene {
                p.insert("scene".into(), json!(s));
            }
            client(g, &root()?)?.call("editor.undo", Json::Object(p))
        }
        EditorCmd::Redo { scene } => {
            let mut p = serde_json::Map::new();
            if let Some(s) = scene {
                p.insert("scene".into(), json!(s));
            }
            client(g, &root()?)?.call("editor.redo", Json::Object(p))
        }
        EditorCmd::Save { all } => client(g, &root()?)?.call("editor.save", json!({"all": all})),
        EditorCmd::Select { objects } => client(g, &root()?)?.call("editor.select", json!({"objects": objects})),
    }
}

fn start(
    g: &Global,
    root: &Path,
    headless: bool,
    scene: Option<&str>,
    wait: bool,
    port: Option<u16>,
) -> CliResult<Report> {
    let deadline = Instant::now() + wait_timeout(g, if wait { 300 } else { 120 });
    if let Some(d) = discovery::find(root) {
        let (c, st) = wait_status(root, Some(d.pid), wait, deadline)?;
        let mut r = status_report(&c, st);
        if let Json::Object(m) = &mut r.data {
            m.insert("alreadyRunning".into(), json!(true));
        }
        r.human = Some(format!("Already running: {}", r.human.unwrap_or_default()));
        return Ok(r);
    }
    if let Some(pid) = project::editor_pid(root) {
        return err(
            Kind::RemoteDisabled,
            format!(
                "The project is already open in an editor (process {pid}) without its control server; close it, \
                 or enable Preferences > Allow local agents there"
            ),
        );
    }
    let exe = spawn::find_tool(Tool::Editor, g.editor.as_deref())?;
    let log = g.log_file.clone().unwrap_or_else(|| root.join("Logs").join("editor.log"));
    let log = std::path::absolute(&log).unwrap_or(log);
    if let Some(d) = log.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let mut cmd = Command::new(&exe);
    cmd.arg("--project").arg(root).arg("--remote").arg("--log-file").arg(&log);
    if headless {
        cmd.arg("--headless");
    }
    if let Some(s) = scene {
        cmd.arg("--scene").arg(s);
    }
    if let Some(p) = port {
        cmd.arg("--remote-port").arg(p.to_string());
    }
    // Not piped, and not holding our caller's pipes: the editor outlives this command.
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    spawn::detach_std_handles();
    let mut child =
        cmd.spawn().map_err(|e| CliError::new(Kind::ToolMissing, format!("Cannot start {}: {e}", exe.display())))?;
    let pid = child.id();
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return err(
                Kind::RunFailed,
                format!("The editor exited ({status}) before its control server answered; see {}", log.display()),
            );
        }
        match wait_status(root, Some(pid), wait, Instant::now()) {
            Ok((c, st)) => {
                let mut r = status_report(&c, st);
                if let Json::Object(m) = &mut r.data {
                    m.insert("alreadyRunning".into(), json!(false));
                    m.insert("log".into(), json!(log.display().to_string()));
                }
                r.human = Some(format!("Started: {}", r.human.unwrap_or_default()));
                return Ok(r);
            }
            Err(e) if Instant::now() > deadline => {
                return err(
                    Kind::Timeout,
                    format!("{}; the editor keeps running (process {pid}, log {})", e.message, log.display()),
                );
            }
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn stop(g: &Global, root: &Path, save: bool, force: bool) -> CliResult<Report> {
    let Some(c) = Client::find(root, call_timeout(g)) else {
        if let Some(pid) = project::editor_pid(root) {
            return err(
                Kind::RemoteDisabled,
                format!("The editor (process {pid}) has no control server; close it there"),
            );
        }
        return Ok(Report::new(json!({"stopped": false, "running": false})).human("No editor is running"));
    };
    let r = c.call("editor.quit", json!({"save": save, "force": force}))?;
    let pid = c.discovery.pid;
    let deadline = Instant::now() + wait_timeout(g, 60);
    // Gone: the process, its discovery file and its project lock.
    while discovery::process_alive(pid) || discovery::path(root).exists() || project::editor_pid(root).is_some() {
        if Instant::now() > deadline {
            return err(Kind::Timeout, format!("The editor (process {pid}) did not exit in time"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let saved = r.data["saved"] == true;
    let discarded = r.data["discarded"] == true;
    let human = format!(
        "Stopped the editor (process {pid}){}",
        if saved {
            "; the scene was saved"
        } else if discarded {
            "; unsaved changes were discarded"
        } else {
            ""
        }
    );
    Ok(Report::new(json!({"stopped": true, "pid": pid, "saved": saved, "discarded": discarded})).human(human))
}

/// Entries of the end of a log file written by the engine (`[info] ...`), filtered and capped before JSON allocation.
fn file_entries(path: &Path, min: u8, limit: usize) -> Vec<Json> {
    use std::collections::VecDeque;
    if limit == 0 {
        return Vec::new();
    }
    let text = zengine_core::files::read_text_file(path).unwrap_or_default();
    let mut ring: VecDeque<(&'static str, String)> = VecDeque::with_capacity(limit.min(1024));
    let mut keeping_last = false;
    for line in text.lines() {
        let (level, rank, msg) = match line {
            l if l.starts_with("[info] ") => ("info", 0u8, &l[7..]),
            l if l.starts_with("[warn] ") => ("warning", 1u8, &l[7..]),
            l if l.starts_with("[error] ") => ("error", 2u8, &l[8..]),
            l if l.starts_with("[exception] ") => ("exception", 3u8, &l[12..]),
            l => {
                // A continuation line of the previous message (only append if that entry passed the level filter).
                if keeping_last && let Some((_, m)) = ring.back_mut() {
                    m.push('\n');
                    m.push_str(l);
                }
                continue;
            }
        };
        if rank >= min {
            if ring.len() == limit {
                ring.pop_front();
            }
            ring.push_back((level, msg.to_owned()));
            keeping_last = true;
        } else {
            keeping_last = false;
        }
    }
    ring.into_iter().map(|(level, message)| json!({"level": level, "message": message})).collect()
}

fn level_rank(level: Option<&str>) -> CliResult<u8> {
    Ok(match level {
        None | Some("info") | Some("all") => 0,
        Some("warn") | Some("warning") => 1,
        Some("error") => 2,
        Some(l) => return err(Kind::Usage, format!("Unknown log level '{l}' (info, warning, error)")),
    })
}

fn logs(
    g: &Global,
    out: &Out,
    root: &Path,
    follow: bool,
    level: Option<&str>,
    since: Option<u64>,
    limit: Option<u64>,
) -> CliResult<Report> {
    let min = level_rank(level)?;
    let Some(c) = Client::find(root, call_timeout(g)) else {
        if follow {
            return err(Kind::Unreachable, "--follow needs a running editor (`zengine editor start`)");
        }
        let file = g.log_file.clone().unwrap_or_else(|| root.join("Logs").join("editor.log"));
        if !file.is_file() {
            return err(Kind::NotFound, format!("No editor is running and there is no {}", file.display()));
        }
        let entries = file_entries(&file, min, limit.unwrap_or(200) as usize);
        let human: String = entries
            .iter()
            .map(|e| format!("[{}] {}\n", e["level"].as_str().unwrap_or(""), e["message"].as_str().unwrap_or("")))
            .collect();
        return Ok(
            Report::new(json!({"source": "file", "file": file.display().to_string(), "entries": entries})).human(human)
        );
    };
    let params = |since: Option<u64>| json!({"level": level, "since": since, "limit": limit});
    if !follow {
        let mut r = c.call("editor.logs", params(since))?;
        if let Json::Object(m) = &mut r.data {
            m.insert("source".into(), json!("editor"));
        }
        return Ok(r);
    }
    // Follow: entries as log lines (ndjson frames or stderr) until the editor exits or --timeout.
    let deadline = g.timeout.map(|t| Instant::now() + Duration::from_secs(t));
    let mut last = since;
    let mut count = 0u64;
    loop {
        match c.call("editor.logs", params(last)) {
            Ok(r) => {
                for e in r.data["entries"].as_array().into_iter().flatten() {
                    let lv = e["level"].as_str().unwrap_or("info");
                    let msg = e["message"].as_str().unwrap_or("");
                    if out.format == crate::output::Format::Human {
                        let mut o = std::io::stdout().lock();
                        let _ = writeln!(o, "[{lv}] {msg}");
                        let _ = o.flush();
                    } else {
                        out.log(lv, msg);
                    }
                    count += 1;
                }
                if let Some(v) = r.data["last"].as_u64() {
                    last = Some(v);
                }
            }
            Err(e) if matches!(e.kind, Kind::Unreachable) => break,
            Err(e) => return Err(e),
        }
        if deadline.is_some_and(|d| Instant::now() > d) {
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    Ok(Report::new(json!({"source": "editor", "followed": count, "last": last})).human(""))
}

// ------------------------------------------------------------------------------------------------ a running game

/// `zengine run --remote`: starts the game (`args`: its command line without `--remote`) detached with its control
/// server and returns once the server answers after the first frame.
pub fn start_game(
    g: &Global,
    root: &Path,
    exe: &Path,
    args: &[std::ffi::OsString],
    port: Option<u16>,
    log: &Path,
) -> CliResult<Report> {
    let session = opt_session(g);
    if let Some(d) = discovery::find_session(root, "player", session.as_deref()) {
        let label = match &session {
            Some(s) => format!(" (session '{s}', process {})", d.pid),
            None => format!(" (process {})", d.pid),
        };
        return err(
            Kind::AlreadyExists,
            format!("A game with a control server already runs for this project{label}; `zengine player stop` first"),
        );
    }
    let mut cmd = Command::new(exe);
    cmd.args(args).arg("--remote");
    if let Some(s) = &session {
        cmd.arg("--session").arg(s);
    }
    if let Some(p) = port {
        cmd.arg("--remote-port").arg(p.to_string());
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    spawn::detach_std_handles();
    let mut child =
        cmd.spawn().map_err(|e| CliError::new(Kind::ToolMissing, format!("Cannot start {}: {e}", exe.display())))?;
    let pid = child.id();
    let deadline = Instant::now() + wait_timeout(g, 120);
    let mut last = String::from("no control server yet");
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return err(
                Kind::RunFailed,
                format!("The game exited ({status}) before its control server answered; see {}", log.display()),
            );
        }
        if let Some(d) = discovery::find_session(root, "player", session.as_deref()).filter(|d| d.pid == pid) {
            let c = Client::new(d, Duration::from_secs(10));
            match c.call("player.status", json!({})) {
                Ok(st) if st.data["ready"] == true => {
                    let mut st = st;
                    if let Json::Object(m) = &mut st.data {
                        m.insert("running".into(), json!(true));
                        m.insert("server".into(), json!({"port": c.discovery.port, "pid": pid}));
                        m.insert("log".into(), json!(log.display().to_string()));
                    }
                    let human = format!("Started: {}", game_status_text(&st.data));
                    return Ok(st.human(human));
                }
                Ok(_) => last = "the first frame is not drawn yet".into(),
                Err(e) => last = e.message,
            }
        }
        if Instant::now() > deadline {
            return err(
                Kind::Timeout,
                format!("The game did not answer in time ({last}); it keeps running (process {pid})"),
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn game_status_text(d: &Json) -> String {
    format!(
        "Game (process {}) on {}: {}, frame {}, scene {}",
        d["pid"],
        d["project"].as_str().unwrap_or("?"),
        d["playMode"].as_str().unwrap_or("?"),
        d["frame"],
        d["scene"].as_str().or(d["sceneName"].as_str()).unwrap_or("-"),
    )
}

pub fn player(g: &Global, c: &PlayerCmd, out: &Out) -> CliResult<Report> {
    let root = control_root(g, true)?;
    let session = opt_session(g);
    if let PlayerCmd::Logs { level, limit, .. } = c
        && discovery::find_session(&root, "player", session.as_deref()).is_none()
    {
        // No game running: the end of its log file.
        let default_name = match &session {
            Some(s) => format!("player.{s}.log"),
            None => "player.log".to_owned(),
        };
        let file = g.log_file.clone().unwrap_or_else(|| root.join("Logs").join(default_name));
        if !file.is_file() {
            return err(Kind::NotFound, format!("No game is running and there is no {}", file.display()));
        }
        let entries = file_entries(&file, level_rank(level.as_deref())?, limit.unwrap_or(200) as usize);
        let human: String = entries
            .iter()
            .map(|e| format!("[{}] {}\n", e["level"].as_str().unwrap_or(""), e["message"].as_str().unwrap_or("")))
            .collect();
        return Ok(
            Report::new(json!({"source": "file", "file": file.display().to_string(), "entries": entries})).human(human)
        );
    }
    if let PlayerCmd::Status = c
        && discovery::find_session(&root, "player", session.as_deref()).is_none()
    {
        let sessions: Vec<Json> = discovery::list_kind(&root, "player")
            .into_iter()
            .map(|d| json!({"session": d.session, "pid": d.pid, "port": d.port}))
            .collect();
        let mut data = json!({"running": false});
        if !sessions.is_empty()
            && let Json::Object(o) = &mut data
        {
            o.insert("sessions".into(), Json::Array(sessions));
        }
        return Ok(Report::new(data).human("No game with a control server is running"));
    }
    let cl = game_client(g, &root)?;
    match c {
        PlayerCmd::Status => {
            let mut st = cl.call("player.status", json!({}))?;
            if let Json::Object(m) = &mut st.data {
                m.insert("running".into(), json!(true));
            }
            let human = game_status_text(&st.data);
            Ok(st.human(human))
        }
        PlayerCmd::Logs { level, since, limit } => {
            let mut r = cl.call("player.logs", json!({"level": level, "since": since, "limit": limit}))?;
            if let Json::Object(m) = &mut r.data {
                m.insert("source".into(), json!("game"));
            }
            Ok(r)
        }
        PlayerCmd::Screenshot { out: file } => {
            let path = std::path::absolute(file).unwrap_or_else(|_| file.clone());
            cl.call("player.screenshot", json!({"path": path.display().to_string()}))
        }
        PlayerCmd::Pause => cl.call("player.pause", json!({"paused": true})),
        PlayerCmd::Resume => cl.call("player.pause", json!({"paused": false})),
        PlayerCmd::Step { frames } => cl.call("player.step", json!({"frames": frames})),
        PlayerCmd::Input {
            key,
            down,
            mouse_x,
            mouse_y,
            mouse_delta_x,
            mouse_delta_y,
            mouse_button,
            wheel,
            text,
            reset,
        } => {
            let mut params = serde_json::Map::new();
            if let Some(v) = key {
                params.insert("key".into(), json!(v));
            }
            if let Some(v) = down {
                params.insert("down".into(), json!(v));
            }
            if let Some(v) = mouse_x {
                params.insert("mouseX".into(), json!(v));
            }
            if let Some(v) = mouse_y {
                params.insert("mouseY".into(), json!(v));
            }
            if let Some(v) = mouse_delta_x {
                params.insert("mouseDeltaX".into(), json!(v));
            }
            if let Some(v) = mouse_delta_y {
                params.insert("mouseDeltaY".into(), json!(v));
            }
            if let Some(v) = mouse_button {
                params.insert("mouseButton".into(), json!(v));
            }
            if let Some(v) = wheel {
                params.insert("wheel".into(), json!(v));
            }
            if let Some(v) = text {
                params.insert("text".into(), json!(v));
            }
            if *reset {
                params.insert("reset".into(), json!(true));
            }
            cl.call("player.input", Json::Object(params))
        }
        PlayerCmd::Stop => {
            let pid = cl.discovery.pid;
            cl.call("player.quit", json!({}))?;
            out.progress(&format!("Waiting for the game (process {pid}) to exit"));
            let deadline = Instant::now() + wait_timeout(g, 60);
            while discovery::process_alive(pid) {
                if Instant::now() > deadline {
                    return err(Kind::Timeout, format!("The game (process {pid}) did not exit in time"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(Report::new(json!({"stopped": true, "pid": pid})).human(format!("Stopped the game (process {pid})")))
        }
    }
}

// ------------------------------------------------------------------------------------------------ play, profile

pub fn multiplayer(g: &Global, c: &crate::cli::MultiplayerCmd) -> CliResult<Report> {
    use crate::cli::MultiplayerCmd::*;
    let root = project::find(g.project.as_deref())?;
    let cl = client(g, &root)?;
    match c {
        Status => cl.call("multiplayer.status", json!({})),
        Stop { index } => cl.call("multiplayer.stop", json!({"player":index})),
        Start { players, headless, peer_hosted, port, wait } => {
            let result = cl.call(
                "multiplayer.start",
                json!({
                    "players": players, "headless": headless, "peerHosted": peer_hosted, "port":port
                }),
            )?;
            if !wait {
                return Ok(result);
            }
            let deadline = Instant::now() + wait_timeout(g, 120);
            for entry in result.data["instances"].as_array().into_iter().flatten() {
                let session = entry["session"].as_str().unwrap_or_default();
                let pid = entry["pid"].as_u64().unwrap_or_default() as u32;
                loop {
                    if !discovery::process_alive(pid) {
                        return err(Kind::RunFailed, format!("{session} exited during startup. See {}", entry["log"]));
                    }
                    if let Some(client) = Client::find_session(&root, "player", Some(session), Duration::from_secs(2))
                        && client.discovery.pid == pid
                        && client.call("player.status", json!({})).is_ok_and(|s| s.data["ready"] == true)
                    {
                        break;
                    }
                    if Instant::now() >= deadline {
                        return err(
                            Kind::Timeout,
                            format!("Still waiting for {session}. Check multiplayer status or use multiplayer stop"),
                        );
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            cl.call("multiplayer.status", json!({}))
        }
    }
}

pub fn play(g: &Global, c: &PlayCmd) -> CliResult<Report> {
    let cl = client(g, &project::find(g.project.as_deref())?)?;
    match c {
        PlayCmd::Start => cl.call("play.start", json!({})),
        PlayCmd::Stop => cl.call("play.stop", json!({})),
        PlayCmd::Pause => cl.call("play.pause", json!({"paused": true})),
        PlayCmd::Resume => cl.call("play.pause", json!({"paused": false})),
        PlayCmd::Step { frames } => cl.call("play.step", json!({"frames": frames})),
        PlayCmd::Status => cl.call("play.status", json!({})),
    }
}

pub fn profile(g: &Global, c: &ProfileCmd) -> CliResult<Report> {
    let connect = || client(g, &control_root(g, g.game)?);
    match c {
        ProfileCmd::Compare { base, new } => {
            let a = zengine_platform::profiler::load_recording(base).map_err(|e| CliError::new(Kind::NotFound, e))?;
            let b = zengine_platform::profiler::load_recording(new).map_err(|e| CliError::new(Kind::NotFound, e))?;
            let diff = zengine_platform::profiler::compare_recordings(&a, &b);
            let mut human = format!(
                "Avg {:.2} -> {:.2} ms  |  P95 {:.2} -> {:.2} ms  |  P99 {:.2} -> {:.2} ms  |  GPU {:.2} -> {:.2} ms\n",
                diff.base_avg_ms,
                diff.new_avg_ms,
                diff.base_p95_ms,
                diff.new_p95_ms,
                diff.base_p99_ms,
                diff.new_p99_ms,
                diff.base_gpu_ms,
                diff.new_gpu_ms,
            );
            for t in diff.tracks.iter().take(20) {
                human += &format!(
                    "  {:<28} {:>6.2} -> {:>6.2} ms ({:+.2} / {:+.1}%)\n",
                    t.name, t.base_avg, t.new_avg, t.delta_ms, t.delta_pct
                );
            }
            let data = serde_json::to_value(&diff).unwrap_or_else(|_| json!({}));
            Ok(Report::new(data).human(human))
        }
        ProfileCmd::Trace { out } => {
            let cl = connect()?;
            let r = cl.call("profile.trace", json!({}))?;
            let file: PathBuf = std::path::absolute(out).unwrap_or_else(|_| out.clone());
            if let Some(d) = file.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let trace = r.data["trace"].as_str().unwrap_or("{}");
            std::fs::write(&file, trace)
                .map_err(|e| CliError::new(Kind::Internal, format!("Cannot write {}: {e}", file.display())))?;
            Ok(Report::new(json!({"file": file.display().to_string()}))
                .human(format!("Wrote Chrome Trace {}", file.display())))
        }
        ProfileCmd::Recording { out } => {
            let cl = connect()?;
            let r = cl.call("profile.recording", json!({}))?;
            let file: PathBuf = std::path::absolute(out).unwrap_or_else(|_| out.clone());
            if let Some(d) = file.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let text = serde_json::to_string(&r.data).unwrap_or_else(|_| "{}".into());
            std::fs::write(&file, text)
                .map_err(|e| CliError::new(Kind::Internal, format!("Cannot write {}: {e}", file.display())))?;
            Ok(Report::new(json!({"file": file.display().to_string()}))
                .human(format!("Wrote recording {}", file.display())))
        }
        ProfileCmd::Memory => connect()?.call("memory.live", json!({})),
        ProfileCmd::RdocCapture => connect()?.call("render.rdoc_capture", json!({})),
        ProfileCmd::Capture { frames, out } => {
            let cl = connect()?;
            let mut r = cl.call("profile.capture", json!({"frames": frames}))?;
            if g.game && *frames > 0 {
                r.warnings.push(
                    "The running player returns profiler samples immediately without waiting for --frames".into(),
                );
            }
            let Some(file) = out else {
                r.human = Some(r.data["csv"].as_str().unwrap_or("").to_owned());
                return Ok(r);
            };
            let file: PathBuf = std::path::absolute(file).unwrap_or_else(|_| file.clone());
            let csv = r.data["csv"].as_str().unwrap_or("");
            if let Some(d) = file.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            std::fs::write(&file, csv)
                .map_err(|e| CliError::new(Kind::Internal, format!("Cannot write {}: {e}", file.display())))?;
            let rows = r.data["rows"].clone();
            let mut out = Report::new(json!({"file": file.display().to_string(), "rows": rows, "frames": frames}))
                .human(format!("Wrote {} ({} rows)", file.display(), rows));
            out.warnings = r.warnings;
            Ok(out)
        }
    }
}

pub fn agent(g: &Global, c: &AgentCmd) -> CliResult<Report> {
    let cl = client(g, &project::find(g.project.as_deref())?)?;
    let (method, p) = match c {
        AgentCmd::Register { role, note, scopes, ttl } => {
            let mut m = serde_json::Map::new();
            if let Some(v) = role {
                m.insert("role".into(), json!(v));
            }
            if let Some(v) = note {
                m.insert("note".into(), json!(v));
            }
            if !scopes.is_empty() {
                m.insert("scopes".into(), json!(scopes));
            }
            if let Some(v) = ttl {
                m.insert("ttlSecs".into(), json!(v));
            }
            ("agent.register", m)
        }
        AgentCmd::Heartbeat { note, scopes, ttl } => {
            let mut m = serde_json::Map::new();
            if let Some(v) = note {
                m.insert("note".into(), json!(v));
            }
            if !scopes.is_empty() {
                m.insert("scopes".into(), json!(scopes));
            }
            if let Some(v) = ttl {
                m.insert("ttlSecs".into(), json!(v));
            }
            ("agent.heartbeat", m)
        }
        AgentCmd::Unregister => ("agent.unregister", serde_json::Map::new()),
        AgentCmd::List { role } => {
            let mut m = serde_json::Map::new();
            if let Some(v) = role {
                m.insert("role".into(), json!(v));
            }
            ("agent.list", m)
        }
        AgentCmd::Events { since, limit, kinds, exclude_self } => {
            let mut m = serde_json::Map::new();
            if let Some(v) = since {
                m.insert("since".into(), json!(v));
            }
            if let Some(v) = limit {
                m.insert("limit".into(), json!(v));
            }
            if !kinds.is_empty() {
                m.insert("kinds".into(), json!(kinds));
            }
            if *exclude_self {
                m.insert("excludeSelf".into(), json!(true));
            }
            ("events.poll", m)
        }
    };
    cl.call(method, Json::Object(p))
}

pub fn lease(g: &Global, c: &LeaseCmd) -> CliResult<Report> {
    let cl = client(g, &project::find(g.project.as_deref())?)?;
    let (method, p) = match c {
        LeaseCmd::Acquire { scope, ttl, reason } => {
            let mut m = serde_json::Map::new();
            m.insert("scope".into(), json!(scope));
            if let Some(v) = ttl {
                m.insert("ttlSecs".into(), json!(v));
            }
            if let Some(v) = reason {
                m.insert("reason".into(), json!(v));
            }
            ("lease.acquire", m)
        }
        LeaseCmd::Renew { id, scope, ttl } => {
            let mut m = serde_json::Map::new();
            if let Some(v) = id {
                m.insert("leaseId".into(), json!(v));
            }
            if let Some(v) = scope {
                m.insert("scope".into(), json!(v));
            }
            if let Some(v) = ttl {
                m.insert("ttlSecs".into(), json!(v));
            }
            ("lease.renew", m)
        }
        LeaseCmd::Release { id, scope, all, force } => {
            let mut m = serde_json::Map::new();
            if let Some(v) = id {
                m.insert("leaseId".into(), json!(v));
            }
            if let Some(v) = scope {
                m.insert("scope".into(), json!(v));
            }
            if *all {
                m.insert("all".into(), json!(true));
            }
            if *force {
                m.insert("force".into(), json!(true));
            }
            ("lease.release", m)
        }
        LeaseCmd::List { owner, scope } => {
            let mut m = serde_json::Map::new();
            if let Some(v) = owner {
                m.insert("owner".into(), json!(v));
            }
            if let Some(v) = scope {
                m.insert("scope".into(), json!(v));
            }
            ("lease.list", m)
        }
    };
    cl.call(method, Json::Object(p))
}
