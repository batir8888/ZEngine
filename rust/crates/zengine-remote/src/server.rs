//! The control server: JSON-RPC over HTTP on 127.0.0.1, one thread per connection.
//!
//! The engine is single-threaded, so a connection thread hands each call to the main thread through a queue
//! ([`Server::try_recv`]) and waits for the answer ([`Incoming::reply`]); the main thread takes calls once per
//! frame. A few calls are answered on the connection thread, so they work while the main thread is busy (a script
//! compile, a modal dialog): `rpc.discover`, `editor.status` / `player.status` (from the snapshot the main thread
//! publishes with [`Server::set_status`]) and `editor.logs` / `player.logs` (the engine log is shared).

use std::io::{self, BufReader};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::json;
use zengine_core::Json;

use crate::discovery::{self, Discovery};
use crate::error::{CliError, CliResult, Kind};
use crate::events::{AgentRegistry, EventLog};
use crate::http;
use crate::methods;
use crate::protocol::{self, INVALID_REQUEST, PARSE_ERROR};
use crate::report::Report;

/// Wakes the main thread when a call arrives (it may be waiting for window messages).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Multi-agent call metadata extracted from HTTP headers (`X-ZEngine-Agent`, `X-ZEngine-If-Match-Rev`)
/// or RPC params (`agentId`, `ifMatchRev`) before per-method parameter validation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallMeta {
    pub agent_id: Option<String>,
    pub if_match_rev: Option<u64>,
}

pub struct Config {
    pub root: PathBuf,
    /// "editor" or "player".
    pub kind: String,
    /// Optional session name (`Temp/ZEngineRemote.<kind>.<session>.json`) for multi-instance servers.
    pub session: Option<String>,
    /// 0: any free port.
    pub port: u16,
    pub version: String,
    pub waker: Option<Waker>,
}

/// A call for the main thread.
pub struct Incoming {
    pub method: String,
    pub params: Json,
    pub meta: CallMeta,
    reply: Sender<CliResult<Report>>,
}

impl Incoming {
    /// Sends the answer (the client may have given up meanwhile).
    pub fn reply(self, r: CliResult<Report>) {
        let _ = self.reply.send(r);
    }
}

struct Shared {
    token: String,
    kind: String,
    started_at: Instant,
    stop: AtomicBool,
    /// Connections being served.
    active: AtomicUsize,
    /// Connections waiting in the worker queue (signals idle keep-alive workers to yield).
    waiting_conns: AtomicUsize,
    /// Calls queued for the main thread and not taken yet.
    queued: AtomicUsize,
    /// Monotonic ms (since `started_at`) until which clients are actively polling `<kind>.status`.
    status_polled_until_ms: AtomicU64,
    /// Monotonic ms (since `started_at`) of the last `set_status` publication.
    status_updated_ms: AtomicU64,
    /// Whether `set_status` has been called at least once with live state.
    has_status: AtomicBool,
    status: Mutex<(Json, Instant)>,
    events: Mutex<EventLog>,
    agents: Mutex<AgentRegistry>,
    tx: Mutex<Sender<Incoming>>,
    waker: Option<Waker>,
}

impl Shared {
    fn now_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }
}

pub struct Server {
    pub port: u16,
    pub token: String,
    root: PathBuf,
    kind: String,
    session: Option<String>,
    rx: Receiver<Incoming>,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
    workers: Vec<JoinHandle<()>>,
    stopped: bool,
}

/// How long a connection waits for the main thread before answering TIMEOUT.
const MAIN_THREAD_WAIT: Duration = Duration::from_secs(3600);
/// Bounded HTTP connection worker pool size (reused across keep-alive connections instead of 1 OS thread per request).
const WORKER_POOL_SIZE: usize = 16;
/// Idle timeout for a persistent HTTP/1.1 keep-alive connection.
const KEEP_ALIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
/// How long after a `<kind>.status` call the main thread refreshes status every frame.
const STATUS_HOT_WINDOW_MS: u64 = 3_000;
/// Periodic fallback refresh interval when no client is actively polling `<kind>.status`.
const STATUS_IDLE_REFRESH_MS: u64 = 250;

impl Server {
    /// Binds 127.0.0.1, starts accepting and writes the discovery file.
    pub fn start(cfg: Config) -> io::Result<Server> {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], cfg.port)))?;
        let port = listener.local_addr()?.port();
        let token = format!("{}{}", zengine_core::Guid::generate(), zengine_core::Guid::generate());
        let (tx, rx) = mpsc::channel();
        let now = Instant::now();
        let shared = Arc::new(Shared {
            token: token.clone(),
            kind: cfg.kind.clone(),
            started_at: now,
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            waiting_conns: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
            status_polled_until_ms: AtomicU64::new(0),
            status_updated_ms: AtomicU64::new(0),
            has_status: AtomicBool::new(false),
            status: Mutex::new((json!({"kind": cfg.kind, "ready": false}), now)),
            events: Mutex::new(EventLog::new()),
            agents: Mutex::new(AgentRegistry::new()),
            tx: Mutex::new(tx),
            waker: cfg.waker,
        });

        let (conn_tx, conn_rx) = mpsc::channel::<TcpStream>();
        let conn_rx = Arc::new(Mutex::new(conn_rx));
        let mut workers = Vec::with_capacity(WORKER_POOL_SIZE);
        for i in 0..WORKER_POOL_SIZE {
            let s2 = shared.clone();
            let rx2 = conn_rx.clone();
            if let Ok(h) = std::thread::Builder::new().name(format!("zengine-remote-w{i}")).spawn(move || {
                loop {
                    let stream = {
                        let guard = rx2.lock().unwrap_or_else(|e| e.into_inner());
                        guard.recv()
                    };
                    let Ok(stream) = stream else { break };
                    s2.waiting_conns.fetch_sub(1, Ordering::AcqRel);
                    if s2.stop.load(Ordering::Acquire) {
                        break;
                    }
                    s2.active.fetch_add(1, Ordering::AcqRel);
                    serve(&s2, stream);
                    s2.active.fetch_sub(1, Ordering::AcqRel);
                }
            }) {
                workers.push(h);
            }
        }

        let s = shared.clone();
        let accept = std::thread::Builder::new().name("zengine-remote".into()).spawn(move || {
            for conn in listener.incoming() {
                if s.stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = conn else { continue };
                s.waiting_conns.fetch_add(1, Ordering::AcqRel);
                if conn_tx.send(stream).is_err() {
                    s.waiting_conns.fetch_sub(1, Ordering::AcqRel);
                    break;
                }
            }
            drop(conn_tx);
        })?;
        let session = cfg.session.as_deref().and_then(discovery::sanitize_session);
        let d = Discovery {
            pid: std::process::id(),
            port,
            token: token.clone(),
            kind: cfg.kind,
            session: session.clone(),
            version: cfg.version,
            project: cfg.root.display().to_string(),
            started_at: discovery::now_rfc3339(),
        };
        let kind = d.kind.clone();
        let server = Server {
            port,
            token,
            root: cfg.root,
            kind,
            session,
            rx,
            shared,
            accept: Some(accept),
            workers,
            stopped: false,
        };
        d.write(&server.root)?;
        Ok(server)
    }

    /// The next queued call, if any.
    pub fn try_recv(&self) -> Option<Incoming> {
        let r = self.rx.try_recv().ok();
        if r.is_some() {
            self.shared.queued.fetch_sub(1, Ordering::SeqCst);
            self.shared.has_status.store(false, Ordering::Release);
        }
        r
    }

    /// Whether calls are waiting for the main thread.
    pub fn has_pending(&self) -> bool {
        self.shared.queued.load(Ordering::SeqCst) > 0
    }

    /// Whether the main thread should rebuild and publish `<kind>.status` JSON on this frame.
    /// Returns true before the initial publish, while clients are actively polling status, or at a low idle cadence
    /// so normal frames without polling avoid per-frame JSON allocations.
    pub fn wants_status_update(&self) -> bool {
        if !self.shared.has_status.load(Ordering::Acquire) {
            return true;
        }
        let now = self.shared.now_ms();
        if now <= self.shared.status_polled_until_ms.load(Ordering::Relaxed) {
            return true;
        }
        now.saturating_sub(self.shared.status_updated_ms.load(Ordering::Relaxed)) >= STATUS_IDLE_REFRESH_MS
    }

    /// The answer of `<kind>.status`, published by the main thread (around long work, after RPCs, or when polled).
    pub fn set_status(&self, status: Json) {
        let now_inst = Instant::now();
        let now_ms = self.shared.now_ms();
        *self.shared.status.lock().unwrap_or_else(|e| e.into_inner()) = (status, now_inst);
        self.shared.status_updated_ms.store(now_ms, Ordering::Relaxed);
        self.shared.has_status.store(true, Ordering::Release);
    }

    /// Appends a workspace event to the off-thread [`EventLog`] ring buffer (`events.poll`).
    pub fn push_event(
        &self,
        kind: &str,
        agent_id: Option<&str>,
        target: Option<&str>,
        rev: Option<u64>,
        data: Json,
    ) -> u64 {
        self.shared.events.lock().unwrap_or_else(|e| e.into_inner()).push(kind, agent_id, target, rev, data)
    }

    /// Number of currently live registered agents in the off-thread [`AgentRegistry`].
    pub fn active_agents_count(&self) -> usize {
        self.shared.agents.lock().unwrap_or_else(|e| e.into_inner()).active_count()
    }

    /// Current sequence cursor of the [`EventLog`].
    pub fn event_cursor(&self) -> u64 {
        self.shared.events.lock().unwrap_or_else(|e| e.into_inner()).last_seq()
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Stops accepting, lets the connections being served finish (up to 3 s) and deletes the discovery file.
    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        self.shared.stop.store(true, Ordering::SeqCst);
        // Unblocks accept().
        let _ = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], self.port)), Duration::from_secs(1));
        if let Some(t) = self.accept.take() {
            let _ = t.join();
        }
        // Calls still queued get an answer instead of waiting forever.
        while let Some(i) = self.try_recv() {
            i.reply(Err(CliError::new(Kind::Unreachable, format!("The {} is shutting down", self.kind))));
        }
        let t0 = Instant::now();
        while self.shared.active.load(Ordering::SeqCst) > 0 && t0.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(10));
        }
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
        discovery::remove_session(&self.root, &self.kind, self.session.as_deref(), std::process::id());
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

fn serve(s: &Shared, stream: TcpStream) {
    let _ = stream.set_nodelay(true);
    let mut reader = BufReader::new(stream);
    let mut first = true;
    loop {
        if s.stop.load(Ordering::Acquire) {
            return;
        }
        let req = if first {
            let _ = reader.get_ref().set_read_timeout(Some(Duration::from_secs(30)));
            first = false;
            match http::read_message_buffered(&mut reader) {
                Ok(r) => r,
                Err(_) => return,
            }
        } else {
            // Wait for the next keep-alive request in short slices so shutdown or queued peers wake promptly.
            let idle_start = Instant::now();
            let _ = reader.get_ref().set_read_timeout(Some(Duration::from_millis(100)));
            loop {
                if s.stop.load(Ordering::Acquire)
                    || s.waiting_conns.load(Ordering::Relaxed) > 0
                    || idle_start.elapsed() >= KEEP_ALIVE_IDLE_TIMEOUT
                {
                    return;
                }
                match http::read_message_buffered(&mut reader) {
                    Ok(r) => break r,
                    Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => continue,
                    Err(_) => return,
                }
            }
        };

        let mut keep_alive =
            req.wants_keep_alive() && !s.stop.load(Ordering::Acquire) && s.waiting_conns.load(Ordering::Relaxed) == 0;
        let mut parts = req.start.split_whitespace();
        let (verb, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let send = |reader: &mut BufReader<TcpStream>, status: u16, reason: &str, body: &Json, ka: bool| -> bool {
            let bytes = serde_json::to_vec(body).unwrap_or_default();
            http::write_response_keep_alive(reader.get_mut(), status, reason, &bytes, ka).is_ok()
        };
        let fail = |code: i64, kind: Kind, m: &str| protocol::failure(&Json::Null, code, kind, m);
        // Browsers send an Origin: no web page may drive the editor.
        if req.header("Origin").is_some() {
            let _ = send(
                &mut reader,
                403,
                "Forbidden",
                &fail(INVALID_REQUEST, Kind::Usage, "Cross-origin requests are refused"),
                false,
            );
            return;
        }
        if verb != "POST" || !(target == "/" || target == "/rpc") {
            let _ = send(
                &mut reader,
                404,
                "Not Found",
                &fail(INVALID_REQUEST, Kind::Usage, "POST JSON-RPC requests to /rpc"),
                false,
            );
            return;
        }
        let auth = req.header("Authorization").unwrap_or("");
        if auth.strip_prefix("Bearer ").map(str::trim) != Some(s.token.as_str()) {
            let _ = send(
                &mut reader,
                401,
                "Unauthorized",
                &fail(
                    INVALID_REQUEST,
                    Kind::Unreachable,
                    "Missing or wrong bearer token (see Temp/ZEngineRemote.json)",
                ),
                false,
            );
            return;
        }
        let body: Json = match serde_json::from_slice(&req.body) {
            Ok(j) => j,
            Err(e) => {
                if !send(
                    &mut reader,
                    200,
                    "OK",
                    &fail(PARSE_ERROR, Kind::Usage, &format!("Invalid JSON: {e}")),
                    keep_alive,
                ) || !keep_alive
                {
                    return;
                }
                continue;
            }
        };
        let base_meta = CallMeta {
            agent_id: req.header("X-ZEngine-Agent").map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
            if_match_rev: match req.header("X-ZEngine-If-Match-Rev") {
                None => None,
                Some(v) => match v.trim().parse::<u64>() {
                    Ok(n) => Some(n),
                    Err(_) => {
                        if !send(
                            &mut reader,
                            200,
                            "OK",
                            &fail(
                                INVALID_REQUEST,
                                Kind::Usage,
                                "X-ZEngine-If-Match-Rev must be a non-negative integer",
                            ),
                            keep_alive,
                        ) || !keep_alive
                        {
                            return;
                        }
                        continue;
                    }
                },
            },
        };
        let answer = match body {
            Json::Array(batch) => {
                let out: Vec<Json> = batch.into_iter().filter_map(|r| call(s, r, &base_meta)).collect();
                if out.is_empty() { None } else { Some(Json::Array(out)) }
            }
            one => call(s, one, &base_meta),
        };
        // Re-check before sending response so we close promptly on shutdown or queued connections.
        if s.stop.load(Ordering::Acquire) || s.waiting_conns.load(Ordering::Relaxed) > 0 {
            keep_alive = false;
        }
        let ok = match answer {
            Some(a) => send(&mut reader, 200, "OK", &a, keep_alive),
            None => http::write_response_keep_alive(reader.get_mut(), 204, "No Content", b"", keep_alive).is_ok(),
        };
        if !ok || !keep_alive {
            return;
        }
    }
}

/// Answers one owned request object without cloning its JSON payload (`None` for a notification).
fn call(s: &Shared, j: Json, base_meta: &CallMeta) -> Option<Json> {
    let req = match protocol::parse_request_owned(j) {
        Ok(r) => r,
        Err(resp) => return Some(resp),
    };
    let outcome = dispatch(s, &req.method, req.params, base_meta);
    req.id.map(|id| protocol::response_owned(id, outcome))
}

/// Extracts optional multi-agent meta-params (`agentId`, `ifMatchRev`) from `params` into `CallMeta`,
/// stripping them before per-method parameter validation.
fn extract_meta(method: &str, params: &mut Json, base: &CallMeta) -> CliResult<CallMeta> {
    let mut meta = base.clone();
    let Some(obj) = params.as_object_mut() else { return Ok(meta) };
    if let Some(v) = obj.remove("agentId")
        && !v.is_null()
    {
        let Some(s) = v.as_str() else {
            return Err(CliError::new(Kind::Usage, format!("{method}: 'agentId' must be a string (got {v})")));
        };
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            meta.agent_id = Some(trimmed.to_owned());
        }
    }
    if let Some(v) = obj.remove("ifMatchRev")
        && !v.is_null()
    {
        let Some(n) = v.as_u64() else {
            return Err(CliError::new(
                Kind::Usage,
                format!("{method}: 'ifMatchRev' must be a non-negative integer (got {v})"),
            ));
        };
        meta.if_match_rev = Some(n);
    }
    Ok(meta)
}

const MAX_BATCH_OPS: usize = 256;

/// Validates a `batch.apply` call and every operation inside `ops[]`.
fn check_batch_params(params: &Json) -> CliResult<()> {
    let Some(obj) = params.as_object() else {
        return Err(CliError::new(Kind::Usage, "batch.apply: params must be an object"));
    };
    for (k, v) in obj {
        if v.is_null() {
            continue;
        }
        match k.as_str() {
            "ops" => {
                if !v.is_array() {
                    return Err(CliError::new(Kind::Usage, "batch.apply: 'ops' must be an array"));
                }
            }
            "dryRun" | "playMode" | "deferSave" => {
                if !v.is_boolean() {
                    return Err(CliError::new(Kind::Usage, format!("batch.apply: '{k}' must be a boolean (got {v})")));
                }
            }
            "scene" | "label" => {
                if !v.is_string() {
                    return Err(CliError::new(Kind::Usage, format!("batch.apply: '{k}' must be a string (got {v})")));
                }
            }
            other => {
                return Err(CliError::new(
                    Kind::Usage,
                    format!(
                        "batch.apply: unknown parameter '{other}' (known: ops, dryRun, deferSave, scene, label, playMode)"
                    ),
                ));
            }
        }
    }
    let Some(ops) = obj.get("ops").and_then(Json::as_array) else {
        return Err(CliError::new(Kind::Usage, "batch.apply: missing parameter 'ops'"));
    };
    if ops.is_empty() {
        return Err(CliError::new(Kind::Usage, "batch.apply: 'ops' must contain at least one operation"));
    }
    if ops.len() > MAX_BATCH_OPS {
        return Err(CliError::new(
            Kind::Usage,
            format!("batch.apply: too many operations ({}, max {MAX_BATCH_OPS})", ops.len()),
        ));
    }
    for (i, op) in ops.iter().enumerate() {
        let Some(o) = op.as_object() else {
            return Err(CliError::new(Kind::Usage, format!("batch.apply: ops[{i}] must be an object")));
        };
        let Some(op_method) = o.get("method").and_then(Json::as_str) else {
            return Err(CliError::new(Kind::Usage, format!("batch.apply: ops[{i}] missing string 'method'")));
        };
        let Some(m) = methods::find(op_method) else {
            return Err(CliError::new(Kind::NotFound, format!("batch.apply: ops[{i}] unknown method '{op_method}'")));
        };
        if m.scope != methods::Scope::Scene {
            return Err(CliError::new(
                Kind::Usage,
                format!("batch.apply: ops[{i}] '{op_method}' is not a scene method"),
            ));
        }
        let op_params = match o.get("params") {
            None | Some(Json::Null) => json!({}),
            Some(p @ Json::Object(_)) => p.clone(),
            Some(other) => {
                return Err(CliError::new(
                    Kind::Usage,
                    format!("batch.apply: ops[{i}].params must be an object (got {other})"),
                ));
            }
        };
        methods::check_params(m, &op_params)
            .map_err(|e| CliError::new(e.kind, format!("batch.apply: ops[{i}] ({op_method}): {}", e.message)))?;
    }
    Ok(())
}

/// Validates `lease.*` parameters.
fn check_lease_params(method: &str, params: &Json) -> CliResult<()> {
    let Some(obj) = params.as_object() else {
        return Err(CliError::new(Kind::Usage, format!("{method}: params must be an object")));
    };
    let check_ty = |k: &str, v: &Json, ty: &str| -> CliResult<()> {
        if v.is_null() {
            return Ok(());
        }
        let ok = match ty {
            "string" => v.is_string(),
            "integer" => v.is_u64(),
            "boolean" => v.is_boolean(),
            _ => true,
        };
        if !ok {
            return Err(CliError::new(Kind::Usage, format!("{method}: '{k}' must be a {ty} (got {v})")));
        }
        Ok(())
    };
    match method {
        "lease.acquire" => {
            for (k, v) in obj {
                match k.as_str() {
                    "scope" | "reason" => check_ty(k, v, "string")?,
                    "ttlSecs" => check_ty(k, v, "integer")?,
                    other => {
                        return Err(CliError::new(
                            Kind::Usage,
                            format!("lease.acquire: unknown parameter '{other}' (known: scope, ttlSecs, reason)"),
                        ));
                    }
                }
            }
            if obj.get("scope").and_then(Json::as_str).is_none_or(|s| s.trim().is_empty()) {
                return Err(CliError::new(Kind::Usage, "lease.acquire: missing parameter 'scope'"));
            }
        }
        "lease.renew" => {
            for (k, v) in obj {
                match k.as_str() {
                    "leaseId" | "scope" => check_ty(k, v, "string")?,
                    "ttlSecs" => check_ty(k, v, "integer")?,
                    other => {
                        return Err(CliError::new(
                            Kind::Usage,
                            format!("lease.renew: unknown parameter '{other}' (known: leaseId, scope, ttlSecs)"),
                        ));
                    }
                }
            }
            if obj.get("leaseId").and_then(Json::as_str).is_none() && obj.get("scope").and_then(Json::as_str).is_none()
            {
                return Err(CliError::new(Kind::Usage, "lease.renew: provide 'leaseId' or 'scope'"));
            }
        }
        "lease.release" => {
            for (k, v) in obj {
                match k.as_str() {
                    "leaseId" | "scope" => check_ty(k, v, "string")?,
                    "all" | "force" => check_ty(k, v, "boolean")?,
                    other => {
                        return Err(CliError::new(
                            Kind::Usage,
                            format!("lease.release: unknown parameter '{other}' (known: leaseId, scope, all, force)"),
                        ));
                    }
                }
            }
        }
        "lease.list" => {
            for (k, v) in obj {
                match k.as_str() {
                    "owner" | "scope" => check_ty(k, v, "string")?,
                    other => {
                        return Err(CliError::new(
                            Kind::Usage,
                            format!("lease.list: unknown parameter '{other}' (known: owner, scope)"),
                        ));
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Validates `agent.*`, `events.poll`, and `scene.shard` / `scene.merge_shards` parameters.
fn check_stage3_params(method: &str, params: &Json) -> CliResult<()> {
    let Some(obj) = params.as_object() else {
        return Err(CliError::new(Kind::Usage, format!("{method}: params must be an object")));
    };
    let check_ty = |k: &str, v: &Json, ty: &str| -> CliResult<()> {
        if v.is_null() {
            return Ok(());
        }
        let ok = match ty {
            "string" => v.is_string(),
            "integer" => v.is_u64(),
            "boolean" => v.is_boolean(),
            "string_array" => v.as_array().is_some_and(|a| a.iter().all(Json::is_string)),
            _ => true,
        };
        if !ok {
            return Err(CliError::new(Kind::Usage, format!("{method}: '{k}' must be a {ty} (got {v})")));
        }
        Ok(())
    };
    match method {
        "agent.register" => {
            for (k, v) in obj {
                match k.as_str() {
                    "role" | "note" => check_ty(k, v, "string")?,
                    "scopes" => check_ty(k, v, "string_array")?,
                    "ttlSecs" => check_ty(k, v, "integer")?,
                    other => {
                        return Err(CliError::new(
                            Kind::Usage,
                            format!("agent.register: unknown parameter '{other}' (known: role, note, scopes, ttlSecs)"),
                        ));
                    }
                }
            }
        }
        "agent.heartbeat" => {
            for (k, v) in obj {
                match k.as_str() {
                    "note" => check_ty(k, v, "string")?,
                    "scopes" => check_ty(k, v, "string_array")?,
                    "ttlSecs" => check_ty(k, v, "integer")?,
                    other => {
                        return Err(CliError::new(
                            Kind::Usage,
                            format!("agent.heartbeat: unknown parameter '{other}' (known: note, scopes, ttlSecs)"),
                        ));
                    }
                }
            }
        }
        "agent.unregister" => {
            if let Some(other) = obj.keys().next() {
                return Err(CliError::new(Kind::Usage, format!("agent.unregister: unknown parameter '{other}'")));
            }
        }
        "agent.list" => {
            for (k, v) in obj {
                match k.as_str() {
                    "role" => check_ty(k, v, "string")?,
                    other => {
                        return Err(CliError::new(
                            Kind::Usage,
                            format!("agent.list: unknown parameter '{other}' (known: role)"),
                        ));
                    }
                }
            }
        }
        "events.poll" => {
            for (k, v) in obj {
                match k.as_str() {
                    "since" | "limit" => check_ty(k, v, "integer")?,
                    "kinds" => check_ty(k, v, "string_array")?,
                    "excludeSelf" => check_ty(k, v, "boolean")?,
                    other => {
                        return Err(CliError::new(
                            Kind::Usage,
                            format!(
                                "events.poll: unknown parameter '{other}' (known: since, limit, kinds, excludeSelf)"
                            ),
                        ));
                    }
                }
            }
        }
        "scene.shard" => {
            for (k, v) in obj {
                match k.as_str() {
                    "scene" => check_ty(k, v, "string")?,
                    "prune" => check_ty(k, v, "boolean")?,
                    other => {
                        return Err(CliError::new(
                            Kind::Usage,
                            format!("scene.shard: unknown parameter '{other}' (known: scene, prune)"),
                        ));
                    }
                }
            }
        }
        "scene.merge_shards" => {
            for (k, v) in obj {
                match k.as_str() {
                    "scene" => check_ty(k, v, "string")?,
                    "dryRun" | "save" => check_ty(k, v, "boolean")?,
                    other => {
                        return Err(CliError::new(
                            Kind::Usage,
                            format!("scene.merge_shards: unknown parameter '{other}' (known: scene, dryRun, save)"),
                        ));
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Answers `agent.*` and `events.poll` directly on the connection thread.
fn handle_off_thread_stage3(s: &Shared, method: &str, params: &Json, meta: &CallMeta) -> Option<CliResult<Report>> {
    match method {
        "events.poll" => {
            let since = params["since"].as_u64();
            let limit = params["limit"].as_u64().unwrap_or(100) as usize;
            let kinds: Option<Vec<String>> =
                params["kinds"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect());
            let exclude_self = params["excludeSelf"].as_bool().unwrap_or(false);
            let exclude = if exclude_self { meta.agent_id.as_deref() } else { None };
            let data = s.events.lock().unwrap_or_else(|e| e.into_inner()).poll(since, limit, kinds.as_deref(), exclude);
            let count = data["count"].as_u64().unwrap_or(0);
            Some(Ok(Report::new(data).human(format!("{count} event(s)"))))
        }
        "agent.register" => {
            let Some(agent_id) = meta.agent_id.as_deref() else {
                return Some(Err(CliError::new(
                    Kind::Usage,
                    "agent.register requires agentId (X-ZEngine-Agent header or agentId param)",
                )));
            };
            let role = params["role"].as_str();
            let note = params["note"].as_str();
            let scopes: Option<Vec<String>> =
                params["scopes"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect());
            let ttl = params["ttlSecs"].as_u64();
            let (mut data, updated) =
                s.agents.lock().unwrap_or_else(|e| e.into_inner()).register(agent_id, role, note, scopes, ttl);
            if let Json::Object(o) = &mut data {
                o.insert("updated".into(), json!(updated));
            }
            s.events.lock().unwrap_or_else(|e| e.into_inner()).push(
                "agent.registered",
                Some(agent_id),
                Some(agent_id),
                None,
                json!({"role": data["role"], "updated": updated}),
            );
            Some(Ok(Report::new(data)
                .human(format!("{} agent '{agent_id}'", if updated { "Updated" } else { "Registered" }))))
        }
        "agent.heartbeat" => {
            let Some(agent_id) = meta.agent_id.as_deref() else {
                return Some(Err(CliError::new(
                    Kind::Usage,
                    "agent.heartbeat requires agentId (X-ZEngine-Agent header or agentId param)",
                )));
            };
            let note = params["note"].as_str();
            let scopes: Option<Vec<String>> =
                params["scopes"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect());
            let ttl = params["ttlSecs"].as_u64();
            let res = s.agents.lock().unwrap_or_else(|e| e.into_inner()).heartbeat(agent_id, note, scopes, ttl);
            Some(res.map(|data| Report::new(data).human(format!("Heartbeat ok for '{agent_id}'"))))
        }
        "agent.unregister" => {
            let Some(agent_id) = meta.agent_id.as_deref() else {
                return Some(Err(CliError::new(
                    Kind::Usage,
                    "agent.unregister requires agentId (X-ZEngine-Agent header or agentId param)",
                )));
            };
            let removed = s.agents.lock().unwrap_or_else(|e| e.into_inner()).unregister(agent_id);
            if removed {
                s.events.lock().unwrap_or_else(|e| e.into_inner()).push(
                    "agent.unregistered",
                    Some(agent_id),
                    Some(agent_id),
                    None,
                    Json::Null,
                );
            }
            Some(Ok(Report::new(json!({"agentId": agent_id, "removed": removed}))
                .human(format!("Unregistered '{agent_id}'"))))
        }
        "agent.list" => {
            let role = params["role"].as_str();
            let agents = s.agents.lock().unwrap_or_else(|e| e.into_inner()).list(role);
            let count = agents.len();
            Some(Ok(Report::new(json!({"count": count, "agents": agents})).human(format!("{count} active agent(s)"))))
        }
        _ => None,
    }
}

/// Enriches `methods::discover()` with `batch.apply`, `lease.*`, and multi-agent protocol metadata.
pub fn discover_with_multi_agent() -> Json {
    let mut doc = methods::discover();
    let result_schema = json!({"name": "result", "schema": {"type": "object", "properties": {"data": {}, "warnings": {"type": "array"}, "human": {"type": "string"}}}});
    if let Some(arr) = doc.get_mut("methods").and_then(Json::as_array_mut) {
        arr.push(json!({
            "name": "batch.apply",
            "summary": "Run multiple scene operations atomically with one rollback/undo boundary and optional ifMatchRev check",
            "paramStructure": "by-name",
            "params": [
                {"name": "ops", "required": true, "description": "Array of {method, params?} scene operations", "schema": {"type": "array"}},
                {"name": "scene", "required": false, "description": "Target scene path or GUID (default: open scene)", "schema": {"type": "string"}},
                {"name": "dryRun", "required": false, "description": "Validate and preview all operations without keeping changes", "schema": {"type": "boolean"}},
                {"name": "deferSave", "required": false, "description": "Keep edits to a non-open cached scene in memory until scene.save", "schema": {"type": "boolean"}},
                {"name": "label", "required": false, "description": "Custom undo step label", "schema": {"type": "string"}},
                {"name": "playMode", "required": false, "description": "Allow applying to the playing scene", "schema": {"type": "boolean"}},
            ],
            "result": result_schema,
            "x-scope": "scene",
            "x-mutates": true,
        }));
        arr.push(json!({
            "name": "lease.acquire",
            "summary": "Acquire or renew a TTL scope lease (scene:<path>[#<objectPath>], asset:<path>, settings[:<key>], scripts)",
            "paramStructure": "by-name",
            "params": [
                {"name": "scope", "required": true, "description": "Scope to lease", "schema": {"type": "string"}},
                {"name": "ttlSecs", "required": false, "description": "Lease TTL in seconds (5..3600, default 60)", "schema": {"type": "integer"}},
                {"name": "reason", "required": false, "description": "Short description shown to conflicting agents", "schema": {"type": "string"}},
            ],
            "result": result_schema,
            "x-scope": "editor",
            "x-mutates": true,
        }));
        arr.push(json!({
            "name": "lease.renew",
            "summary": "Extend the TTL of an existing lease held by this agent",
            "paramStructure": "by-name",
            "params": [
                {"name": "leaseId", "required": false, "description": "Lease id returned by lease.acquire", "schema": {"type": "string"}},
                {"name": "scope", "required": false, "description": "Exact scope string of the lease", "schema": {"type": "string"}},
                {"name": "ttlSecs", "required": false, "description": "New TTL in seconds (5..3600, default 60)", "schema": {"type": "integer"}},
            ],
            "result": result_schema,
            "x-scope": "editor",
            "x-mutates": true,
        }));
        arr.push(json!({
            "name": "lease.release",
            "summary": "Release one lease (by leaseId/scope) or all leases held by this agent (all: true)",
            "paramStructure": "by-name",
            "params": [
                {"name": "leaseId", "required": false, "description": "Lease id to release", "schema": {"type": "string"}},
                {"name": "scope", "required": false, "description": "Scope to release", "schema": {"type": "string"}},
                {"name": "all", "required": false, "description": "Release all leases owned by this agent", "schema": {"type": "boolean"}},
                {"name": "force", "required": false, "description": "Force-release another agent's lease", "schema": {"type": "boolean"}},
            ],
            "result": result_schema,
            "x-scope": "editor",
            "x-mutates": true,
        }));
        arr.push(json!({
            "name": "lease.list",
            "summary": "List active TTL scope leases",
            "paramStructure": "by-name",
            "params": [
                {"name": "owner", "required": false, "description": "Filter by owner agentId", "schema": {"type": "string"}},
                {"name": "scope", "required": false, "description": "Filter by overlapping scope", "schema": {"type": "string"}},
            ],
            "result": result_schema,
            "x-scope": "editor",
            "x-mutates": false,
        }));
        arr.push(json!({
            "name": "agent.register",
            "summary": "Register or update an AI agent in the daemon directory (answered off-thread)",
            "paramStructure": "by-name",
            "params": [
                {"name": "role", "required": false, "description": "Agent role (e.g. level, code, qa)", "schema": {"type": "string"}},
                {"name": "note", "required": false, "description": "Current task summary visible to peer agents", "schema": {"type": "string"}},
                {"name": "scopes", "required": false, "description": "Scopes the agent intends to work on", "schema": {"type": "array"}},
                {"name": "ttlSecs", "required": false, "description": "Registration TTL in seconds (10..3600, default 120)", "schema": {"type": "integer"}},
            ],
            "result": result_schema,
            "x-scope": "server",
            "x-mutates": true,
        }));
        arr.push(json!({
            "name": "agent.heartbeat",
            "summary": "Refresh registration TTL and status note for an active agent (answered off-thread)",
            "paramStructure": "by-name",
            "params": [
                {"name": "note", "required": false, "description": "Updated task summary", "schema": {"type": "string"}},
                {"name": "scopes", "required": false, "description": "Updated working scopes", "schema": {"type": "array"}},
                {"name": "ttlSecs", "required": false, "description": "New TTL in seconds (10..3600, default 120)", "schema": {"type": "integer"}},
            ],
            "result": result_schema,
            "x-scope": "server",
            "x-mutates": true,
        }));
        arr.push(json!({
            "name": "agent.unregister",
            "summary": "Remove this agent from the active directory (answered off-thread)",
            "paramStructure": "by-name",
            "params": [],
            "result": result_schema,
            "x-scope": "server",
            "x-mutates": true,
        }));
        arr.push(json!({
            "name": "agent.list",
            "summary": "List active registered agents (answered off-thread)",
            "paramStructure": "by-name",
            "params": [
                {"name": "role", "required": false, "description": "Filter by agent role", "schema": {"type": "string"}},
            ],
            "result": result_schema,
            "x-scope": "server",
            "x-mutates": false,
        }));
        arr.push(json!({
            "name": "events.poll",
            "summary": "Poll workspace change events since a sequence cursor (answered off-thread)",
            "paramStructure": "by-name",
            "params": [
                {"name": "since", "required": false, "description": "Return events with seq > since", "schema": {"type": "integer"}},
                {"name": "limit", "required": false, "description": "Max events returned (1..500, default 100)", "schema": {"type": "integer"}},
                {"name": "kinds", "required": false, "description": "Filter by event kind strings", "schema": {"type": "array"}},
                {"name": "excludeSelf", "required": false, "description": "Exclude events emitted by this agentId", "schema": {"type": "boolean"}},
            ],
            "result": result_schema,
            "x-scope": "server",
            "x-mutates": false,
        }));
        arr.push(json!({
            "name": "scene.shard",
            "summary": "Export a scene into a conflict-free per-root-subtree directory (<scene>.d/) writing only changed shards",
            "paramStructure": "by-name",
            "params": [
                {"name": "scene", "required": false, "description": "Target scene path or GUID (default: open scene)", "schema": {"type": "string"}},
                {"name": "prune", "required": false, "description": "Delete obsolete shard files for removed roots (default true)", "schema": {"type": "boolean"}},
            ],
            "result": result_schema,
            "x-scope": "scene",
            "x-mutates": false,
        }));
        arr.push(json!({
            "name": "scene.merge_shards",
            "summary": "Reassemble a scene from its <scene>.d/ root shards, validating unique IDs and reloading/saving the scene",
            "paramStructure": "by-name",
            "params": [
                {"name": "scene", "required": false, "description": "Target scene path or GUID (default: open scene)", "schema": {"type": "string"}},
                {"name": "dryRun", "required": false, "description": "Validate shards without applying changes", "schema": {"type": "boolean"}},
                {"name": "save", "required": false, "description": "Also write the merged .scene file to disk (default true)", "schema": {"type": "boolean"}},
            ],
            "result": result_schema,
            "x-scope": "scene",
            "x-mutates": true,
        }));
    }
    if let Some(o) = doc.as_object_mut() {
        o.insert(
            "x-multiAgent".into(),
            json!({
                "headers": ["X-ZEngine-Agent", "X-ZEngine-If-Match-Rev"],
                "metaParams": ["agentId", "ifMatchRev"],
                "scriptCheckOnly": "scripts.compile accepts checkOnly: true to compile into Temp/ScriptCheck/<agentId> without modifying the live assembly",
                "playerSessions": "Temp/ZEngineRemote.player.<session>.json via --session <id>",
                "multiSceneCache": "Scene methods targeting non-open scenes use an in-memory per-scene cache with rev, UndoStack, and optional deferSave: true",
                "selectiveUndo": "editor.undo / editor.redo with agentId selectively revert/reapply that agent's delta when commuting; accepts optional scene param",
                "leases": ["lease.acquire", "lease.renew", "lease.release", "lease.list"],
                "agents": ["agent.register", "agent.heartbeat", "agent.unregister", "agent.list"],
                "events": "events.poll",
                "shardedScenes": ["scene.shard", "scene.merge_shards"],
                "settingsSections": "project.settings.get/set track per-section revisions and merge into ProjectSettings.json by section",
            }),
        );
    }
    doc
}

fn dispatch(s: &Shared, method: &str, mut params: Json, base_meta: &CallMeta) -> CliResult<Report> {
    let meta = extract_meta(method, &mut params, base_meta)?;
    if method == "batch.apply" {
        check_batch_params(&params)?;
    } else if matches!(method, "lease.acquire" | "lease.renew" | "lease.release" | "lease.list") {
        check_lease_params(method, &params)?;
    } else if matches!(
        method,
        "agent.register"
            | "agent.heartbeat"
            | "agent.unregister"
            | "agent.list"
            | "events.poll"
            | "scene.shard"
            | "scene.merge_shards"
    ) {
        check_stage3_params(method, &params)?;
        if let Some(res) = handle_off_thread_stage3(s, method, &params, &meta) {
            return res;
        }
    } else {
        let m = methods::find(method)
            .ok_or_else(|| CliError::new(Kind::NotFound, format!("Unknown method '{method}' (see rpc.discover)")))?;
        let check_only =
            if method == "scripts.compile" { params.as_object_mut().and_then(|o| o.remove("checkOnly")) } else { None };
        if let Some(v) = &check_only
            && !v.is_null()
            && !v.is_boolean()
        {
            return Err(CliError::new(
                Kind::Usage,
                format!("scripts.compile: 'checkOnly' must be a boolean (got {v})"),
            ));
        }
        let defer_save = if m.scope == methods::Scope::Scene && m.mutates {
            params.as_object_mut().and_then(|o| o.remove("deferSave"))
        } else {
            None
        };
        if let Some(v) = &defer_save
            && !v.is_null()
            && !v.is_boolean()
        {
            return Err(CliError::new(Kind::Usage, format!("{method}: 'deferSave' must be a boolean (got {v})")));
        }
        let undo_scene = if matches!(method, "editor.undo" | "editor.redo") {
            params.as_object_mut().and_then(|o| o.remove("scene"))
        } else {
            None
        };
        if let Some(v) = &undo_scene
            && !v.is_null()
            && !v.is_string()
        {
            return Err(CliError::new(Kind::Usage, format!("{method}: 'scene' must be a string (got {v})")));
        }
        methods::check_params(m, &params)?;
        if let Some(v) = check_only
            && let Some(o) = params.as_object_mut()
        {
            o.insert("checkOnly".into(), v);
        }
        if let Some(v) = defer_save
            && let Some(o) = params.as_object_mut()
        {
            o.insert("deferSave".into(), v);
        }
        if let Some(v) = undo_scene
            && let Some(o) = params.as_object_mut()
        {
            o.insert("scene".into(), v);
        }
    }
    let status_method = format!("{}.status", s.kind);
    let logs_method = format!("{}.logs", s.kind);
    if method == "rpc.discover" {
        static DISCOVER_CACHE: LazyLock<Json> = LazyLock::new(discover_with_multi_agent);
        return Ok(Report::new(DISCOVER_CACHE.clone()));
    }
    if method == status_method {
        s.status_polled_until_ms.store(s.now_ms().saturating_add(STATUS_HOT_WINDOW_MS), Ordering::Relaxed);
        let (mut status, at) = s.status.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Json::Object(o) = &mut status {
            o.insert("updatedMsAgo".into(), json!(at.elapsed().as_millis() as u64));
            o.insert("queued".into(), json!(s.queued.load(Ordering::SeqCst)));
        }
        return Ok(Report::new(status));
    }
    if method == logs_method {
        return crate::logs::query(&params);
    }
    let (reply, rx) = mpsc::channel();
    s.queued.fetch_add(1, Ordering::SeqCst);
    let sent = s.tx.lock().unwrap_or_else(|e| e.into_inner()).send(Incoming {
        method: method.to_owned(),
        params,
        meta,
        reply,
    });
    if sent.is_err() {
        s.queued.fetch_sub(1, Ordering::SeqCst);
        return Err(CliError::new(Kind::Unreachable, "The editor is shutting down"));
    }
    if let Some(w) = &s.waker {
        w();
    }
    match rx.recv_timeout(MAIN_THREAD_WAIT) {
        Ok(r) => r,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(CliError::new(Kind::Timeout, "The editor did not answer in time")),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err(CliError::new(Kind::Unreachable, "The editor stopped before answering"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_meta_prefers_params_over_headers() {
        let base = CallMeta { agent_id: Some("hdr-agent".into()), if_match_rev: Some(5) };
        let mut params = json!({"name": "Cube", "agentId": "param-agent", "ifMatchRev": 7});
        let meta = extract_meta("object.create", &mut params, &base).unwrap();
        assert_eq!(meta.agent_id.as_deref(), Some("param-agent"));
        assert_eq!(meta.if_match_rev, Some(7));
        assert!(params.get("agentId").is_none());
        assert!(params.get("ifMatchRev").is_none());
        assert_eq!(params["name"], "Cube");
    }

    #[test]
    fn batch_apply_validation_checks_sub_ops() {
        assert!(check_batch_params(&json!({})).is_err());
        assert!(check_batch_params(&json!({"ops": []})).is_err());
        assert!(check_batch_params(&json!({"ops": [{"method": "editor.save"}]})).is_err());
        assert!(check_batch_params(&json!({"ops": [{"method": "object.create", "params": {"name": "A"}}]})).is_ok());
        assert!(check_batch_params(&json!({"ops": [{"method": "object.create"}]})).is_err());
    }
}
