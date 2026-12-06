//! A static file server for Build And Run of web builds: browsers do not load a game's `game.pak` or WebAssembly
//! from `file://` pages, so the editor serves the build folder on 127.0.0.1 and opens it in the default browser.
//! One server per editor process: started on first use (a port the system picks), it then serves the folder of the
//! latest web build.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use zengine_core::log_info;

struct Server {
    port: u16,
    root: Arc<Mutex<PathBuf>>,
}

static SERVER: OnceLock<Result<Server, String>> = OnceLock::new();

/// Serves `dir` and returns its URL (`http://127.0.0.1:<port>/`).
pub fn serve(dir: &Path) -> Result<String, String> {
    let server = SERVER.get_or_init(start).as_ref().map_err(Clone::clone)?;
    *server.root.lock().unwrap_or_else(|e| e.into_inner()) = dir.to_path_buf();
    Ok(format!("http://127.0.0.1:{}/", server.port))
}

fn start() -> Result<Server, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("Cannot start the web server: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let root = Arc::new(Mutex::new(PathBuf::new()));
    let shared = root.clone();
    std::thread::Builder::new()
        .name("zengine-web-server".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let root = shared.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let _ = std::thread::Builder::new().name("zengine-web-request".into()).spawn(move || {
                    let _ = handle(stream, &root);
                });
            }
        })
        .map_err(|e| format!("Cannot start the web server: {e}"))?;
    log_info!("Web builds are served on http://127.0.0.1:{port}/");
    Ok(Server { port, root })
}

/// The content type of a file of a web build.
fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|x| x.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript",
        "wasm" => "application/wasm",
        "json" => "application/json",
        "png" => "image/png",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

/// Answers the GET (or HEAD) requests of one connection.
fn handle(stream: TcpStream, root: &Path) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut out = stream;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        // Headers up to the empty line (requests here carry no body).
        let mut if_none_match = String::new();
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = header.split_once(':')
                && name.trim().eq_ignore_ascii_case("if-none-match")
            {
                if_none_match = value.trim().to_owned();
            }
        }
        let mut parts = line.split_whitespace();
        let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
        let head = method == "HEAD";
        if method != "GET" && !head {
            respond(&mut out, 405, "Method Not Allowed", "text/plain", b"", None, false)?;
            continue;
        }
        let path = target.split(['?', '#']).next().unwrap_or("/");
        let rel = Path::new(path.trim_start_matches('/'));
        // Only plain names below the build folder.
        if !rel.components().all(|c| matches!(c, Component::Normal(_))) && !path.trim_start_matches('/').is_empty() {
            respond(&mut out, 403, "Forbidden", "text/plain", b"", None, head)?;
            continue;
        }
        let mut file = root.join(rel);
        if file.is_dir() {
            file = file.join("index.html");
        }
        // The browser asks again each time (no-cache) and gets 304 for a file it has, until a build rewrites it.
        let tag = etag(&file);
        if tag.as_ref().is_some_and(|t| if_none_match.split(',').any(|m| m.trim() == t)) {
            respond(&mut out, 304, "Not Modified", content_type(&file), b"", tag.as_deref(), true)?;
            continue;
        }
        match std::fs::read(&file) {
            Ok(body) => respond(&mut out, 200, "OK", content_type(&file), &body, tag.as_deref(), head)?,
            Err(_) => respond(&mut out, 404, "Not Found", "text/plain", b"Not found", None, head)?,
        }
    }
}

/// The entity tag of a file: its size and the time it was written (a build rewrites only the files that changed).
fn etag(file: &Path) -> Option<String> {
    let m = std::fs::metadata(file).ok().filter(|m| m.is_file())?;
    let written = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("\"{:x}-{:x}\"", m.len(), written.as_nanos()))
}

/// Writes a response; `head_only` (HEAD, 304) leaves the body out.
fn respond(
    out: &mut TcpStream,
    status: u16,
    reason: &str,
    ty: &str,
    body: &[u8],
    tag: Option<&str>,
    head_only: bool,
) -> std::io::Result<()> {
    let tag = tag.map(|t| format!("ETag: {t}\r\n")).unwrap_or_default();
    let length = if status == 304 { String::new() } else { format!("Content-Length: {}\r\n", body.len()) };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {ty}\r\n{length}Cache-Control: no-cache\r\n\
         Cross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\n{tag}\r\n"
    );
    out.write_all(head.as_bytes())?;
    if !head_only {
        out.write_all(body)?;
    }
    out.flush()
}
