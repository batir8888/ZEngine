//! HTTP client (FR-NET-05): http/https through ureq (rustls), plus file:// URLs. Each request runs on its own
//! worker thread; the game polls it. Scripts use ZEngine.Networking.WebRequest.

use std::collections::HashMap;
#[cfg(not(target_os = "emscripten"))]
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
#[cfg(not(target_os = "emscripten"))]
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct HttpRequestSpec {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// 0 = no limit beyond the system defaults.
    pub timeout_seconds: u32,
    pub follow_redirects: bool,
}

impl Default for HttpRequestSpec {
    fn default() -> Self {
        Self {
            method: "GET".into(),
            url: String::new(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout_seconds: 0,
            follow_redirects: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum HttpResultKind {
    #[default]
    InProgress = 0,
    Success = 1,
    ConnectionError = 2,
    ProtocolError = 3,
    DataProcessingError = 4,
}

#[derive(Clone, Debug, Default)]
pub struct HttpResponse {
    pub kind: HttpResultKind,
    pub status: u16,
    pub error: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    /// 0..1, or -1 when the size is unknown.
    pub download: f32,
    pub upload: f32,
    pub downloaded_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollState {
    Running,
    Finished,
    UnknownId,
}

struct Request {
    response: Mutex<Option<Arc<HttpResponse>>>,
    aborted: AtomicBool,
    /// f32 bits.
    down: AtomicU32,
    up: AtomicU32,
    received: AtomicU64,
}

/// (next id, live requests).
type RequestTable = (i32, HashMap<i32, Arc<Request>>);

static REQUESTS: LazyLock<Mutex<RequestTable>> = LazyLock::new(|| Mutex::new((1, HashMap::new())));

fn requests() -> MutexGuard<'static, RequestTable> {
    REQUESTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts a request; returns its id (> 0).
pub fn begin(spec: HttpRequestSpec) -> i32 {
    let r = Arc::new(Request {
        response: Mutex::new(None),
        aborted: AtomicBool::new(false),
        down: AtomicU32::new((-1.0f32).to_bits()),
        up: AtomicU32::new(0.0f32.to_bits()),
        received: AtomicU64::new(0),
    });
    let id = {
        let mut t = requests();
        let id = t.0;
        t.0 += 1;
        t.1.insert(id, r.clone());
        id
    };
    // Web builds have no threads (and no HTTP client yet): the request completes right away.
    #[cfg(target_os = "emscripten")]
    {
        let res = run(&spec, &r);
        *r.response.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(res));
    }
    #[cfg(not(target_os = "emscripten"))]
    {
        let r_fallback = r.clone();
        let spec_fallback = spec.clone();
        if std::thread::Builder::new()
            .name(format!("zengine-http-{id}"))
            .spawn(move || {
                let res = run(&spec, &r);
                *r.response.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(res));
            })
            .is_err()
        {
            let res = run(&spec_fallback, &r_fallback);
            *r_fallback.response.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(res));
        }
    }
    id
}

pub fn poll(id: i32) -> (PollState, Option<Progress>) {
    let Some(r) = requests().1.get(&id).cloned() else { return (PollState::UnknownId, None) };
    let p = Progress {
        download: f32::from_bits(r.down.load(Ordering::Relaxed)),
        upload: f32::from_bits(r.up.load(Ordering::Relaxed)),
        downloaded_bytes: r.received.load(Ordering::Relaxed),
    };
    let done = r.response.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    (if done { PollState::Finished } else { PollState::Running }, Some(p))
}

/// The response; `None` while running.
pub fn result(id: i32) -> Option<Arc<HttpResponse>> {
    let r = requests().1.get(&id).cloned()?;
    r.response.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn abort(id: i32) {
    if let Some(r) = requests().1.get(&id) {
        r.aborted.store(true, Ordering::Relaxed);
    }
}

/// Aborts if needed and forgets the request.
pub fn release(id: i32) {
    if let Some(r) = requests().1.remove(&id) {
        r.aborted.store(true, Ordering::Relaxed);
    }
}

pub fn active_count() -> usize {
    requests().1.values().filter(|r| r.response.lock().unwrap_or_else(|e| e.into_inner()).is_none()).count()
}

/// Blocking convenience.
pub fn fetch(spec: HttpRequestSpec) -> HttpResponse {
    let r = Request {
        response: Mutex::new(None),
        aborted: AtomicBool::new(false),
        down: AtomicU32::new(0),
        up: AtomicU32::new(0),
        received: AtomicU64::new(0),
    };
    run(&spec, &r)
}

fn fail(kind: HttpResultKind, error: impl Into<String>) -> HttpResponse {
    HttpResponse { kind, error: error.into(), ..Default::default() }
}

fn run(spec: &HttpRequestSpec, r: &Request) -> HttpResponse {
    let url = spec.url.trim();
    if url.len() >= 7 && url[..7].eq_ignore_ascii_case("file://") {
        return run_file(spec, &url[7..]);
    }
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return fail(HttpResultKind::ConnectionError, format!("Unsupported protocol in {url}"));
    }
    run_http(spec, url, r)
}

/// `file:///C:/path`, `file://C:/path` or `file:///home/x`; percent-escapes are decoded.
fn run_file(spec: &HttpRequestSpec, rest: &str) -> HttpResponse {
    if spec.method != "GET" && spec.method != "HEAD" {
        return fail(HttpResultKind::ConnectionError, "Only GET is supported for file:// URLs");
    }
    let mut path = percent_decode(rest);
    // "/C:/x" -> "C:/x" on Windows.
    if cfg!(windows) && path.len() >= 3 && path.as_bytes()[0] == b'/' && path.as_bytes()[2] == b':' {
        path.remove(0);
    }
    match std::fs::read(&path) {
        Ok(body) => HttpResponse { kind: HttpResultKind::Success, status: 200, body, ..Default::default() },
        Err(_) => fail(HttpResultKind::ConnectionError, format!("Cannot read file {path}")),
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(target_os = "emscripten")]
fn run_http(_: &HttpRequestSpec, url: &str, _: &Request) -> HttpResponse {
    fail(HttpResultKind::ConnectionError, format!("HTTP requests are not supported in web builds yet: {url}"))
}

#[cfg(not(target_os = "emscripten"))]
fn run_http(spec: &HttpRequestSpec, url: &str, r: &Request) -> HttpResponse {
    let mut cfg = ureq::Agent::config_builder().http_status_as_error(false).max_redirects(if spec.follow_redirects {
        10
    } else {
        0
    });
    if spec.timeout_seconds > 0 {
        cfg = cfg.timeout_global(Some(Duration::from_secs(spec.timeout_seconds as u64)));
    }
    let agent: ureq::Agent = cfg.build().into();
    let mut req = ureq::http::Request::builder().method(spec.method.as_str()).uri(url);
    for (k, v) in &spec.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let req = match req.body(spec.body.clone()) {
        Ok(q) => q,
        Err(e) => return fail(HttpResultKind::ConnectionError, format!("Malformed request: {e}")),
    };
    if r.aborted.load(Ordering::Relaxed) {
        return fail(HttpResultKind::ConnectionError, "Request aborted");
    }
    let mut resp = match agent.run(req) {
        Ok(resp) => resp,
        Err(e) => return fail(HttpResultKind::ConnectionError, e.to_string()),
    };
    r.up.store(1.0f32.to_bits(), Ordering::Relaxed);
    let status = resp.status();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .map(|(k, v)| (k.as_str().to_owned(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
        .collect();
    let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    let mut body = Vec::new();
    let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut buf = [0u8; 64 * 1024];
    loop {
        if r.aborted.load(Ordering::Relaxed) {
            return fail(HttpResultKind::ConnectionError, "Request aborted");
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                body.extend_from_slice(&buf[..n]);
                r.received.store(body.len() as u64, Ordering::Relaxed);
                if let Some(t) = total.filter(|t| *t > 0) {
                    r.down.store(((body.len() as f64 / t as f64).min(1.0) as f32).to_bits(), Ordering::Relaxed);
                }
            }
            Err(e) => return fail(HttpResultKind::ConnectionError, e.to_string()),
        }
    }
    r.down.store(1.0f32.to_bits(), Ordering::Relaxed);
    let code = status.as_u16();
    let (kind, error) = if code >= 400 {
        let reason = status.canonical_reason().map(|s| format!("HTTP/1.1 {code} {s}"));
        (HttpResultKind::ProtocolError, reason.unwrap_or_else(|| format!("HTTP/1.1 {code}")))
    } else {
        (HttpResultKind::Success, String::new())
    };
    HttpResponse { kind, status: code, error, headers, body }
}

/// Decodes PNG/JPEG/TGA/BMP/... bytes to RGBA8 (top row first): `(width, height, pixels)`.
pub fn decode_image(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory(data).ok()?.into_rgba8();
    Some((img.width(), img.height(), img.into_raw()))
}
