//! The control server: JSON-RPC over HTTP on 127.0.0.1, one thread per connection.
//!
//! The engine is single-threaded, so a connection thread hands each call to the main thread through a queue
//! ([`Server::try_recv`]) and waits for the answer ([`Incoming::reply`]); the main thread takes calls once per
//! frame. A few calls are answered on the connection thread, so they work while the main thread is busy (a script
//! compile, a modal dialog): `rpc.discover`, `editor.status` / `player.status` (from the snapshot the main thread
//! publishes with [`Server::set_status`]) and `editor.logs` / `player.logs` (the engine log is shared).

use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::json;
use zengine_core::Json;

use crate::discovery::{self, Discovery};
use crate::error::{CliError, CliResult, Kind};
use crate::http;
use crate::methods;
use crate::protocol::{self, INVALID_REQUEST, PARSE_ERROR};
use crate::report::Report;

/// Wakes the main thread when a call arrives (it may be waiting for window messages).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

pub struct Config {
    pub root: PathBuf,
    /// "editor" or "player".
    pub kind: String,
    /// 0: any free port.
    pub port: u16,
    pub version: String,
    pub waker: Option<Waker>,
}

/// A call for the main thread.
pub struct Incoming {
    pub method: String,
    pub params: Json,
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
    stop: AtomicBool,
    /// Connections being served.
    active: AtomicUsize,
    /// Calls queued for the main thread and not taken yet.
    queued: AtomicUsize,
    status: Mutex<(Json, Instant)>,
    tx: Mutex<Sender<Incoming>>,
    waker: Option<Waker>,
}

pub struct Server {
    pub port: u16,
    pub token: String,
    root: PathBuf,
    kind: String,
    rx: Receiver<Incoming>,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
    stopped: bool,
}

/// How long a connection waits for the main thread before answering TIMEOUT.
const MAIN_THREAD_WAIT: Duration = Duration::from_secs(3600);

impl Server {
    /// Binds 127.0.0.1, starts accepting and writes the discovery file.
    pub fn start(cfg: Config) -> io::Result<Server> {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], cfg.port)))?;
        let port = listener.local_addr()?.port();
        let token = format!("{}{}", zengine_core::Guid::generate(), zengine_core::Guid::generate());
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            token: token.clone(),
            kind: cfg.kind.clone(),
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
            status: Mutex::new((json!({"kind": cfg.kind, "ready": false}), Instant::now())),
            tx: Mutex::new(tx),
            waker: cfg.waker,
        });
        let s = shared.clone();
        let accept = std::thread::Builder::new().name("zengine-remote".into()).spawn(move || {
            for conn in listener.incoming() {
                if s.stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = conn else { continue };
                s.active.fetch_add(1, Ordering::SeqCst);
                let s2 = s.clone();
                let spawned = std::thread::Builder::new().name("zengine-remote-conn".into()).spawn(move || {
                    serve(&s2, stream);
                    s2.active.fetch_sub(1, Ordering::SeqCst);
                });
                if spawned.is_err() {
                    s.active.fetch_sub(1, Ordering::SeqCst);
                }
            }
        })?;
        let d = Discovery {
            pid: std::process::id(),
            port,
            token: token.clone(),
            kind: cfg.kind,
            version: cfg.version,
            project: cfg.root.display().to_string(),
            started_at: discovery::now_rfc3339(),
        };
        let kind = d.kind.clone();
        let server = Server { port, token, root: cfg.root, kind, rx, shared, accept: Some(accept), stopped: false };
        d.write(&server.root)?;
        Ok(server)
    }

    /// The next queued call, if any.
    pub fn try_recv(&self) -> Option<Incoming> {
        let r = self.rx.try_recv().ok();
        if r.is_some() {
            self.shared.queued.fetch_sub(1, Ordering::SeqCst);
        }
        r
    }

    /// Whether calls are waiting for the main thread.
    pub fn has_pending(&self) -> bool {
        self.shared.queued.load(Ordering::SeqCst) > 0
    }

    /// The answer of `<kind>.status`, published by the main thread (every frame, and around long work).
    pub fn set_status(&self, status: Json) {
        *self.shared.status.lock().unwrap_or_else(|e| e.into_inner()) = (status, Instant::now());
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
        discovery::remove_kind(&self.root, &self.kind, std::process::id());
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

fn serve(s: &Shared, mut stream: TcpStream) {
    if s.stop.load(Ordering::SeqCst) {
        return;
    }
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_nodelay(true);
    let Ok(req) = http::read_message(&mut stream) else { return };
    let mut parts = req.start.split_whitespace();
    let (verb, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let send = |stream: &mut TcpStream, status: u16, reason: &str, body: &Json| {
        let _ = http::write_response(stream, status, reason, body.to_string().as_bytes());
    };
    let fail = |code: i64, kind: Kind, m: &str| protocol::failure(&Json::Null, code, kind, m);
    // Browsers send an Origin: no web page may drive the editor.
    if req.header("Origin").is_some() {
        return send(
            &mut stream,
            403,
            "Forbidden",
            &fail(INVALID_REQUEST, Kind::Usage, "Cross-origin requests are refused"),
        );
    }
    if verb != "POST" || !(target == "/" || target == "/rpc") {
        return send(
            &mut stream,
            404,
            "Not Found",
            &fail(INVALID_REQUEST, Kind::Usage, "POST JSON-RPC requests to /rpc"),
        );
    }
    let auth = req.header("Authorization").unwrap_or("");
    if auth.strip_prefix("Bearer ").map(str::trim) != Some(s.token.as_str()) {
        return send(
            &mut stream,
            401,
            "Unauthorized",
            &fail(INVALID_REQUEST, Kind::Unreachable, "Missing or wrong bearer token (see Temp/ZEngineRemote.json)"),
        );
    }
    let body: Json = match serde_json::from_slice(&req.body) {
        Ok(j) => j,
        Err(e) => return send(&mut stream, 200, "OK", &fail(PARSE_ERROR, Kind::Usage, &format!("Invalid JSON: {e}"))),
    };
    let answer = match &body {
        Json::Array(batch) => {
            let out: Vec<Json> = batch.iter().filter_map(|r| call(s, r)).collect();
            if out.is_empty() { None } else { Some(Json::Array(out)) }
        }
        one => call(s, one),
    };
    match answer {
        Some(a) => send(&mut stream, 200, "OK", &a),
        None => {
            let _ = http::write_response(&mut stream, 204, "No Content", b"");
        }
    }
}

/// Answers one request object (`None` for a notification).
fn call(s: &Shared, j: &Json) -> Option<Json> {
    let req = match protocol::parse_request(j) {
        Ok(r) => r,
        Err(resp) => return Some(resp),
    };
    let outcome = dispatch(s, &req.method, req.params);
    req.id.map(|id| protocol::response(&id, &outcome))
}

fn dispatch(s: &Shared, method: &str, params: Json) -> CliResult<Report> {
    let m = methods::find(method)
        .ok_or_else(|| CliError::new(Kind::NotFound, format!("Unknown method '{method}' (see rpc.discover)")))?;
    methods::check_params(m, &params)?;
    let status_method = format!("{}.status", s.kind);
    let logs_method = format!("{}.logs", s.kind);
    if method == "rpc.discover" {
        return Ok(Report::new(methods::discover()));
    }
    if method == status_method {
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
    let sent =
        s.tx.lock().unwrap_or_else(|e| e.into_inner()).send(Incoming { method: method.to_owned(), params, reply });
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
