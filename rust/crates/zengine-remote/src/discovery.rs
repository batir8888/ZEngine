//! The discovery files: how clients find a running control server. The editor writes
//! `<project>/Temp/ZEngineRemote.json`, a game run with `--remote` writes `<project>/Temp/ZEngineRemote.player.json`
//! (both may run at once).
//!
//! `{pid, port, token, kind: "editor"|"player", version, project, startedAt}`. The server writes it when it starts
//! and deletes it when it stops; a file whose process is gone (a crash) is stale and ignored.

use std::path::{Path, PathBuf};

use serde_json::json;
use zengine_core::Json;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discovery {
    pub pid: u32,
    pub port: u16,
    /// Bearer token of every request.
    pub token: String,
    /// "editor" or "player".
    pub kind: String,
    /// Optional session name for multi-instance servers (`Temp/ZEngineRemote.<kind>.<session>.json`).
    pub session: Option<String>,
    /// Version of the engine that serves.
    pub version: String,
    /// Project root (absolute).
    pub project: String,
    /// RFC 3339 UTC.
    pub started_at: String,
}

/// `<project>/Temp/ZEngineRemote.json`, the editor's file.
pub fn path(root: &Path) -> PathBuf {
    path_for(root, "editor")
}

/// Sanitizes a session identifier for filenames (`[A-Za-z0-9_-]`, up to 48 chars); empty -> `None`.
pub fn sanitize_session(raw: &str) -> Option<String> {
    let clean: String =
        raw.trim().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(48).collect();
    if clean.is_empty() { None } else { Some(clean) }
}

/// The file of a server kind: `ZEngineRemote.json` for the editor, `ZEngineRemote.<kind>.json` otherwise.
pub fn path_for(root: &Path, kind: &str) -> PathBuf {
    path_for_session(root, kind, None)
}

/// The file of a server kind and optional session: `ZEngineRemote.<kind>.<session>.json` when `session` is given.
pub fn path_for_session(root: &Path, kind: &str, session: Option<&str>) -> PathBuf {
    let name = match session.and_then(sanitize_session) {
        Some(s) => format!("ZEngineRemote.{kind}.{s}.json"),
        None if kind == "editor" => "ZEngineRemote.json".to_owned(),
        None => format!("ZEngineRemote.{kind}.json"),
    };
    root.join("Temp").join(name)
}

impl Discovery {
    pub fn to_json(&self) -> Json {
        let mut obj = serde_json::Map::new();
        obj.insert("pid".into(), json!(self.pid));
        obj.insert("port".into(), json!(self.port));
        obj.insert("token".into(), json!(self.token));
        obj.insert("kind".into(), json!(self.kind));
        if let Some(s) = &self.session {
            obj.insert("session".into(), json!(s));
        }
        obj.insert("version".into(), json!(self.version));
        obj.insert("project".into(), json!(self.project));
        obj.insert("startedAt".into(), json!(self.started_at));
        Json::Object(obj)
    }

    pub fn from_json(j: &Json) -> Option<Discovery> {
        let s = |k: &str| j.get(k).and_then(Json::as_str).map(str::to_owned);
        Some(Discovery {
            pid: j.get("pid")?.as_u64()? as u32,
            port: j.get("port")?.as_u64()? as u16,
            token: s("token")?,
            kind: s("kind").unwrap_or_else(|| "editor".into()),
            session: s("session").and_then(|v| sanitize_session(&v)),
            version: s("version").unwrap_or_default(),
            project: s("project").unwrap_or_default(),
            started_at: s("startedAt").unwrap_or_default(),
        })
    }

    /// Writes the file of `root` for its kind and optional session (atomically: a temporary file renamed over it).
    pub fn write(&self, root: &Path) -> std::io::Result<()> {
        let p = path_for_session(root, &self.kind, self.session.as_deref());
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = p.with_extension(format!("json.{}.tmp", self.pid));
        std::fs::write(&tmp, serde_json::to_string_pretty(&self.to_json()).unwrap_or_default() + "\n")?;
        std::fs::rename(&tmp, &p)
    }

    /// The editor's file of `root` as written, stale or not.
    pub fn read(root: &Path) -> Option<Discovery> {
        Discovery::read_kind(root, "editor")
    }

    /// The file of a server kind, stale or not.
    pub fn read_kind(root: &Path, kind: &str) -> Option<Discovery> {
        Discovery::read_session(root, kind, None)
    }

    /// The file of a server kind and optional session, stale or not.
    pub fn read_session(root: &Path, kind: &str, session: Option<&str>) -> Option<Discovery> {
        let text = std::fs::read_to_string(path_for_session(root, kind, session)).ok()?;
        Discovery::from_json(&serde_json::from_str(&text).ok()?)
    }

    /// Whether this file describes `root` and its process still runs.
    pub fn is_live_for(&self, root: &Path) -> bool {
        same_path(Path::new(&self.project), root) && process_alive(self.pid)
    }
}

/// The running editor server of the project at `root`, if any (stale files are ignored).
pub fn find(root: &Path) -> Option<Discovery> {
    find_kind(root, "editor")
}

/// The running server of a kind ("editor", "player") of the project at `root`.
pub fn find_kind(root: &Path, kind: &str) -> Option<Discovery> {
    find_session(root, kind, None)
}

/// The running server of a kind and optional session (`ZEngineRemote.<kind>.<session>.json`).
pub fn find_session(root: &Path, kind: &str, session: Option<&str>) -> Option<Discovery> {
    Discovery::read_session(root, kind, session).filter(|d| d.is_live_for(root))
}

/// Lists all live servers of `kind` for `root` (both the default slot and any named sessions).
pub fn list_kind(root: &Path, kind: &str) -> Vec<Discovery> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(root.join("Temp")) else { return out };
    let default_name =
        if kind == "editor" { "ZEngineRemote.json".to_owned() } else { format!("ZEngineRemote.{kind}.json") };
    let session_prefix = format!("ZEngineRemote.{kind}.");
    for entry in rd.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let matches = name == default_name || (name.starts_with(&session_prefix) && name.ends_with(".json"));
        if !matches {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
        let Ok(j) = serde_json::from_str::<Json>(&text) else { continue };
        if let Some(d) = Discovery::from_json(&j)
            && d.kind == kind
            && d.is_live_for(root)
        {
            out.push(d);
        }
    }
    out.sort_by(|a, b| a.session.cmp(&b.session).then(a.pid.cmp(&b.pid)));
    out
}

/// Deletes the editor's file of `root` if it is the one process `pid` wrote.
pub fn remove(root: &Path, pid: u32) {
    remove_kind(root, "editor", pid);
}

/// Deletes the file of a server kind if it is the one process `pid` wrote.
pub fn remove_kind(root: &Path, kind: &str, pid: u32) {
    remove_session(root, kind, None, pid);
}

/// Deletes the file of a server kind and optional session if it is the one process `pid` wrote.
pub fn remove_session(root: &Path, kind: &str, session: Option<&str>, pid: u32) {
    if Discovery::read_session(root, kind, session).is_none_or(|d| d.pid == pid) {
        let _ = std::fs::remove_file(path_for_session(root, kind, session));
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().replace('\\', "/");
        let s = s.trim_end_matches('/').to_owned();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    norm(a) == norm(b)
}

/// Whether a process with this id is running.
#[cfg(windows)]
pub fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return false;
    }
    // SAFETY: plain Win32 calls; the handle is checked and closed.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok && code == STILL_ACTIVE as u32
    }
}

/// Whether a process with this id is running.
#[cfg(not(windows))]
pub fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let p = Path::new("/proc").join(pid.to_string());
    if Path::new("/proc/self").exists() {
        // A zombie (exited, not reaped yet) still has a /proc entry.
        return std::fs::read_to_string(p.join("stat"))
            .ok()
            .and_then(|s| s.rsplit_once(')').map(|(_, r)| !r.trim_start().starts_with('Z')))
            .unwrap_or(false);
    }
    true
}

/// Now as RFC 3339 UTC (`2026-10-19T08:30:00Z`).
pub fn now_rfc3339() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem / 60 % 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_read_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut d = Discovery {
            pid: std::process::id(),
            port: 1234,
            token: "abc".into(),
            kind: "editor".into(),
            session: None,
            version: "1".into(),
            project: root.display().to_string(),
            started_at: now_rfc3339(),
        };
        d.write(root).unwrap();
        assert_eq!(Discovery::read(root), Some(d.clone()));
        assert_eq!(find(root), Some(d.clone()));
        assert!(find(&root.join("Other")).is_none());
        remove(root, d.pid + 1);
        assert!(path(root).exists(), "another process's file stays");
        d.pid = u32::MAX - 7;
        d.write(root).unwrap();
        assert!(find(root).is_none(), "a dead process's file is stale");
        remove(root, d.pid);
        assert!(!path(root).exists());

        // A game's file sits next to the editor's.
        d.pid = std::process::id();
        d.kind = "player".into();
        d.write(root).unwrap();
        assert!(path_for(root, "player").ends_with("ZEngineRemote.player.json"));
        assert!(find(root).is_none());
        assert_eq!(find_kind(root, "player"), Some(d.clone()));
        // Named player sessions live side by side without colliding.
        let mut s1 = d.clone();
        s1.port = 1235;
        s1.session = Some("agent-a".into());
        s1.write(root).unwrap();
        let mut s2 = d.clone();
        s2.port = 1236;
        s2.session = Some("agent-b".into());
        s2.write(root).unwrap();
        assert_eq!(find_session(root, "player", Some("agent-a")), Some(s1.clone()));
        assert_eq!(find_session(root, "player", Some("agent-b")), Some(s2.clone()));
        assert_eq!(list_kind(root, "player").len(), 3);
        remove_session(root, "player", Some("agent-a"), d.pid);
        assert!(find_session(root, "player", Some("agent-a")).is_none());
        assert_eq!(find_session(root, "player", Some("agent-b")), Some(s2));
        remove_session(root, "player", Some("agent-b"), d.pid);
        remove_kind(root, "player", d.pid);
        assert!(!path_for(root, "player").exists());
    }

    #[test]
    fn rfc3339() {
        let s = now_rfc3339();
        assert_eq!(s.len(), 20);
        assert!(s.starts_with("20") && s.ends_with('Z'));
    }
}
