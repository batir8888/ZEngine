//! Version control integration (FR-COL-02).
//!
//! Providers implement one VCS behind a common interface; the editor talks only to [`VcsProvider`]. Git is built in
//! (it drives the `git` command line); further providers are added with [`register`]. Paths are relative to the
//! project root with '/' separators. Operations on an asset also cover its .meta file.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI8, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use zengine_core::Json;
use zengine_core::files::write_text_file;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VcsState {
    #[default]
    Unchanged,
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

impl VcsState {
    pub fn name(self) -> &'static str {
        match self {
            VcsState::Modified => "Modified",
            VcsState::Added => "Added",
            VcsState::Deleted => "Deleted",
            VcsState::Renamed => "Renamed",
            VcsState::Untracked => "Untracked",
            VcsState::Conflicted => "Conflicted",
            VcsState::Unchanged => "Unchanged",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VcsFile {
    /// Project-relative.
    pub path: String,
    pub state: VcsState,
    pub staged: bool,
    /// Owner of a lock (empty: not locked).
    pub locked_by: String,
}

/// Result of [`VcsProvider::status`].
#[derive(Clone, Debug, Default)]
pub struct VcsStatus {
    pub branch: String,
    pub files: Vec<VcsFile>,
}

impl VcsStatus {
    pub fn find(&self, path: &str) -> Option<&VcsFile> {
        self.files.iter().find(|f| f.path == path)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VcsCommit {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VcsResult {
    pub ok: bool,
    /// Tool output (errors included).
    pub output: String,
}

impl VcsResult {
    fn err(output: impl Into<String>) -> Self {
        Self { ok: false, output: output.into() }
    }
}

/// One version control system. Methods take `&self` so a provider can be shared between threads; providers keep
/// their caches in atomics or mutexes.
pub trait VcsProvider: Send + Sync {
    fn name(&self) -> &str;
    /// The tool is installed.
    fn available(&self) -> bool;
    fn is_repository(&self, root: &Path) -> bool;
    /// New repository with ignore rules for Library/Temp/Logs/...
    fn init(&self, root: &Path) -> VcsResult;
    /// Changed files and the current branch; `None` when the status cannot be read.
    fn status(&self, root: &Path) -> Option<VcsStatus>;
    fn commit(&self, root: &Path, files: &[String], message: &str) -> VcsResult;
    /// Discards local changes (added files are only removed from version control, never deleted).
    fn revert(&self, root: &Path, files: &[String]) -> VcsResult;
    fn pull(&self, root: &Path) -> VcsResult;
    fn push(&self, root: &Path) -> VcsResult;
    fn history(&self, root: &Path, path: &str, max: usize) -> Vec<VcsCommit>;
    fn diff(&self, root: &Path, path: &str) -> VcsResult;
    /// Exclusive locks (Git: Git LFS file locking, needs a remote that supports it).
    fn supports_locking(&self, _root: &Path) -> bool {
        false
    }
    fn lock(&self, _root: &Path, _files: &[String], _lock: bool) -> VcsResult {
        VcsResult::err("Locking is not supported")
    }
    fn locks(&self, _root: &Path) -> Option<Vec<VcsFile>> {
        None
    }
}

// ------------------------------------------------------------------ registry
static REGISTRY: LazyLock<Mutex<Vec<Arc<dyn VcsProvider>>>> =
    LazyLock::new(|| Mutex::new(vec![Arc::new(GitProvider::new()) as Arc<dyn VcsProvider>]));

pub fn register(provider: impl VcsProvider + 'static) {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::new(provider));
}

pub fn providers() -> Vec<Arc<dyn VcsProvider>> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn find(name: &str) -> Option<Arc<dyn VcsProvider>> {
    providers().into_iter().find(|p| p.name() == name)
}

/// Adds `"<path>.meta"` for every asset path that has one on disk, keeping the order.
pub fn with_meta_files(root: &Path, paths: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(paths.len() * 2);
    let mut seen: HashSet<String> = HashSet::with_capacity(paths.len() * 2);
    let mut add = |p: String| {
        if seen.insert(p.clone()) {
            out.push(p);
        }
    };
    for p in paths {
        add(p.clone());
        if p.len() > 5 && p.ends_with(".meta") {
            continue;
        }
        let meta = format!("{p}.meta");
        if root.join(&meta).exists() {
            add(meta);
        }
    }
    out
}

// ------------------------------------------------------------------ processes
/// Default limit of [`run_process`] in the C++ engine.
pub const DEFAULT_PROCESS_TIMEOUT: Duration = Duration::from_millis(120_000);

/// Runs a program (searched on PATH) without a console window and collects stdout+stderr as UTF-8. Standard input
/// is the null device, so credential prompts fail instead of hanging. An empty `cwd` keeps the current directory;
/// `timeout` `None` waits forever. A process still running at the timeout is killed and "\n(timed out)" is appended
/// to the output.
pub fn run_process<S: AsRef<OsStr>>(exe: &str, args: &[S], cwd: &Path, timeout: Option<Duration>) -> VcsResult {
    let (mut reader, writer) = match std::io::pipe() {
        Ok(p) => p,
        Err(_) => return VcsResult::err("pipe failed"),
    };
    let writer2 = match writer.try_clone() {
        Ok(w) => w,
        Err(_) => return VcsResult::err("pipe failed"),
    };
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(writer).stderr(writer2);
    if !cwd.as_os_str().is_empty() {
        cmd.current_dir(cwd);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let spawned = cmd.spawn();
    drop(cmd); // closes our copies of the write end: the reader sees EOF when the process ends
    let mut child = match spawned {
        Ok(c) => c,
        Err(_) => return VcsResult::err(format!("Could not start '{exe}'")),
    };
    let reader_thread = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = reader.read_to_end(&mut out);
        out
    });
    let mut timed_out = false;
    let status = match zengine_platform::os::wait_child_timeout(&mut child, timeout) {
        Ok(Some(s)) => Some(s),
        Ok(None) => {
            timed_out = true;
            let _ = child.kill();
            child.wait().ok()
        }
        Err(_) => None,
    };
    let out = reader_thread.join().unwrap_or_default();
    let mut output = String::from_utf8_lossy(&out).into_owned();
    if timed_out {
        output.push_str("\n(timed out)");
    }
    VcsResult { ok: !timed_out && status.is_some_and(|s| s.success()), output }
}

// ------------------------------------------------------------------ git
/// The built-in Git provider (drives the `git` command line).
#[derive(Debug)]
pub struct GitProvider {
    /// -1 unknown, 0 no, 1 yes.
    available: AtomicI8,
    lfs: AtomicI8,
}

impl Default for GitProvider {
    fn default() -> Self {
        Self::new()
    }
}

fn trim_end(s: &str) -> String {
    s.trim_end_matches(['\n', '\r', ' ']).to_owned()
}

impl GitProvider {
    pub fn new() -> Self {
        Self { available: AtomicI8::new(-1), lfs: AtomicI8::new(-1) }
    }

    fn git_t<S: AsRef<str>>(&self, root: &Path, args: &[S], timeout_ms: u64) -> VcsResult {
        // Never page, never ask for credentials interactively.
        let mut a: Vec<&str> =
            vec!["-c", "core.quotepath=off", "-c", "credential.interactive=never", "-c", "core.safecrlf=false"];
        a.extend(args.iter().map(|s| s.as_ref()));
        run_process("git", &a, root, Some(Duration::from_millis(timeout_ms)))
    }

    fn git<S: AsRef<str>>(&self, root: &Path, args: &[S]) -> VcsResult {
        self.git_t(root, args, 60_000)
    }

    /// The project folder relative to the repository top (git reports paths from there).
    /// Walks `root.ancestors()` for `.git` first to avoid spawning `git rev-parse --show-prefix`.
    fn prefix(&self, root: &Path) -> String {
        if let Ok(abs) = std::path::absolute(root) {
            for anc in abs.ancestors() {
                if anc.join(".git").exists() {
                    if let Ok(rel) = abs.strip_prefix(anc) {
                        if rel.as_os_str().is_empty() {
                            return String::new();
                        }
                        let mut s = rel.to_string_lossy().replace('\\', "/");
                        if !s.ends_with('/') {
                            s.push('/');
                        }
                        return s;
                    }
                    break;
                }
            }
        }
        let r = self.git(root, &["rev-parse", "--show-prefix"]);
        if r.ok { trim_end(&r.output) } else { String::new() }
    }
}

impl VcsProvider for GitProvider {
    fn name(&self) -> &str {
        "Git"
    }

    fn available(&self) -> bool {
        let mut a = self.available.load(Ordering::Relaxed);
        if a < 0 {
            a = run_process("git", &["--version"], Path::new(""), Some(Duration::from_secs(10))).ok as i8;
            self.available.store(a, Ordering::Relaxed);
        }
        a == 1
    }

    fn is_repository(&self, root: &Path) -> bool {
        let r = self.git(root, &["rev-parse", "--is-inside-work-tree"]);
        r.ok && r.output.contains("true")
    }

    fn init(&self, root: &Path) -> VcsResult {
        let r = self.git(root, &["init"]);
        if !r.ok {
            return r;
        }
        let ignore = root.join(".gitignore");
        if !ignore.exists() {
            // Generated folders are rebuilt by the editor and never versioned (FR-PRJ-03).
            let _ = write_text_file(
                &ignore,
                "/Library/\n/Temp/\n/Logs/\n/UserSettings/\n/Build/\n/obj/\n*.csproj\n*.sln\n*.slnx\n.vs/\n",
            );
        }
        // Text assets keep LF line endings for clean diffs on every platform.
        let attrs = root.join(".gitattributes");
        if !attrs.exists() {
            let _ = write_text_file(
                &attrs,
                "*.scene text eol=lf\n*.prefab text eol=lf\n*.mat text eol=lf\n*.meta text eol=lf\n*.json text eol=lf\n\
                 *.png binary\n*.jpg binary\n*.wav binary\n*.ogg binary\n*.glb binary\n*.fbx binary\n",
            );
        }
        r
    }

    fn status(&self, root: &Path) -> Option<VcsStatus> {
        let prefix = self.prefix(root);
        let r = self.git(root, &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all", "--", "."]);
        if !r.ok {
            return None;
        }
        let s = r.output.as_bytes();
        let mut branch_head = String::new();
        let mut initial_branch = false;
        let mut files = Vec::new();
        let mut i = 0;
        let nth_space_after = |rec: &[u8], spaces: usize| -> Option<usize> {
            let mut count = 0;
            for (idx, &b) in rec.iter().enumerate() {
                if b == b' ' {
                    count += 1;
                    if count == spaces {
                        return Some(idx + 1);
                    }
                }
            }
            None
        };
        while i < s.len() {
            let end = s[i..].iter().position(|&c| c == 0).map_or(s.len(), |p| i + p);
            let rec = &s[i..end];
            i = (end + 1).min(s.len());
            if rec.is_empty() {
                continue;
            }
            match rec[0] {
                b'#' => {
                    if let Some(rest) = rec.strip_prefix(b"# branch.oid ") {
                        if rest == b"(initial)" {
                            initial_branch = true;
                        }
                    } else if let Some(rest) = rec.strip_prefix(b"# branch.head ") {
                        branch_head = String::from_utf8_lossy(rest).into_owned();
                    }
                }
                b'?' if rec.len() >= 2 => {
                    let path = String::from_utf8_lossy(&rec[2..]);
                    let Some(rel) = path.strip_prefix(prefix.as_str()) else { continue };
                    files.push(VcsFile {
                        path: rel.to_owned(),
                        state: VcsState::Untracked,
                        staged: false,
                        locked_by: String::new(),
                    });
                }
                b'1' | b'2' | b'u' if rec.len() >= 4 => {
                    let kind = rec[0];
                    let (x, y) = (rec[2], rec[3]);
                    let path_off = match kind {
                        b'1' => nth_space_after(rec, 8),
                        b'2' => {
                            // Renamed/copied entry: a second NUL-terminated origPath follows this record.
                            i = s[i..].iter().position(|&c| c == 0).map_or(s.len(), |p| i + p + 1);
                            nth_space_after(rec, 9)
                        }
                        _ => nth_space_after(rec, 10),
                    };
                    let Some(off) = path_off else { continue };
                    let path = String::from_utf8_lossy(&rec[off..]);
                    let Some(rel) = path.strip_prefix(prefix.as_str()) else { continue };
                    let state = if kind == b'u' {
                        VcsState::Conflicted
                    } else if kind == b'2' && x == b'R' {
                        VcsState::Renamed
                    } else if x == b'A' {
                        VcsState::Added
                    } else if x == b'D' || y == b'D' {
                        VcsState::Deleted
                    } else {
                        VcsState::Modified
                    };
                    files.push(VcsFile { path: rel.to_owned(), state, staged: x != b'.', locked_by: String::new() });
                }
                _ => {}
            }
        }
        let branch = if initial_branch || branch_head.is_empty() {
            "(no commits)".to_owned()
        } else if branch_head == "(detached)" {
            "HEAD".to_owned()
        } else {
            branch_head
        };
        Some(VcsStatus { branch, files })
    }

    fn commit(&self, root: &Path, files: &[String], message: &str) -> VcsResult {
        if files.is_empty() {
            return VcsResult::err("Nothing selected to commit");
        }
        let cfg = self.git(root, &["config", "--get-regexp", "^user\\.(name|email)$"]);
        let (mut has_name, mut has_email) = (false, false);
        for line in cfg.output.lines() {
            if let Some(v) = line.strip_prefix("user.name") {
                has_name = !v.trim().is_empty();
            } else if let Some(v) = line.strip_prefix("user.email") {
                has_email = !v.trim().is_empty();
            }
        }
        if !has_name || !has_email {
            return VcsResult::err(
                "Git does not know who you are: set user.name and user.email (git config --global user.name \"...\")",
            );
        }
        let mut add: Vec<&str> = vec!["add", "-A", "--"];
        add.extend(files.iter().map(String::as_str));
        let r = self.git(root, &add);
        if !r.ok {
            return r;
        }
        let mut commit: Vec<&str> = vec!["commit", "-m", message, "--"];
        commit.extend(files.iter().map(String::as_str));
        self.git(root, &commit)
    }

    fn revert(&self, root: &Path, files: &[String]) -> VcsResult {
        let st = self.status(root).unwrap_or_default();
        let (mut restore, mut unstage): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
        for p in files {
            match st.find(p) {
                None => {}
                Some(f) if f.state == VcsState::Untracked => {} // nothing to go back to
                Some(f) if f.state == VcsState::Added => unstage.push(p),
                Some(_) => restore.push(p),
            }
        }
        let mut total = VcsResult { ok: true, output: String::new() };
        if !restore.is_empty() {
            let mut a = vec!["checkout", "HEAD", "--"];
            a.extend(restore);
            let r = self.git(root, &a);
            total.ok &= r.ok;
            total.output += &r.output;
        }
        if !unstage.is_empty() {
            let mut a = vec!["rm", "--cached", "-q", "--"];
            a.extend(unstage);
            let r = self.git(root, &a);
            total.ok &= r.ok;
            total.output += &r.output;
        }
        total
    }

    fn pull(&self, root: &Path) -> VcsResult {
        self.git_t(root, &["pull", "--ff-only"], 300_000)
    }

    fn push(&self, root: &Path) -> VcsResult {
        self.git_t(root, &["push"], 300_000)
    }

    fn history(&self, root: &Path, path: &str, max: usize) -> Vec<VcsCommit> {
        let max = max.to_string();
        let mut a = vec![
            "-c",
            "i18n.logOutputEncoding=UTF-8",
            "log",
            "-n",
            &max,
            "--date=short",
            "--format=%h%x1f%an%x1f%ad%x1f%s%x1e",
        ];
        if !path.is_empty() {
            a.push("--");
            a.push(path);
        }
        let r = self.git(root, &a);
        if !r.ok {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut rest = r.output.as_str();
        while let Some(end) = rest.find('\x1e') {
            let rec = rest[..end].trim_start_matches(['\n', '\r']);
            rest = &rest[end + 1..];
            let parts: Vec<&str> = rec.split('\x1f').collect();
            if parts.len() < 4 {
                continue;
            }
            out.push(VcsCommit {
                hash: parts[0].to_owned(),
                author: parts[1].to_owned(),
                date: parts[2].to_owned(),
                message: parts[3].to_owned(),
            });
        }
        out
    }

    fn diff(&self, root: &Path, path: &str) -> VcsResult {
        self.git(root, &["--no-pager", "diff", "HEAD", "--", path])
    }

    fn supports_locking(&self, root: &Path) -> bool {
        let mut l = self.lfs.load(Ordering::Relaxed);
        if l < 0 {
            l = self.git(root, &["lfs", "version"]).ok as i8;
            self.lfs.store(l, Ordering::Relaxed);
        }
        l == 1 && !trim_end(&self.git(root, &["remote"]).output).is_empty()
    }

    fn lock(&self, root: &Path, files: &[String], lock: bool) -> VcsResult {
        let verb = if lock { "lock" } else { "unlock" };
        if files.len() <= 1 {
            let mut total = VcsResult { ok: true, output: String::new() };
            for p in files {
                let r = self.git_t(root, &["lfs", verb, p], 60_000);
                total.ok &= r.ok;
                total.output += &r.output;
            }
            return total;
        }
        use std::sync::atomic::AtomicUsize;
        let next = AtomicUsize::new(0);
        let results: Vec<Mutex<Option<VcsResult>>> = (0..files.len()).map(|_| Mutex::new(None)).collect();
        let workers = files.len().min(4);
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(p) = files.get(i) else { break };
                        let r = self.git_t(root, &["lfs", verb, p], 60_000);
                        *results[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
                    }
                });
            }
        });
        let mut total = VcsResult { ok: true, output: String::new() };
        for slot in results {
            if let Some(r) = slot.into_inner().unwrap_or_else(|e| e.into_inner()) {
                total.ok &= r.ok;
                total.output += &r.output;
            }
        }
        total
    }

    fn locks(&self, root: &Path) -> Option<Vec<VcsFile>> {
        let r = self.git_t(root, &["lfs", "locks", "--json"], 60_000);
        if !r.ok {
            return None;
        }
        let Ok(Json::Array(j)) = serde_json::from_str::<Json>(&r.output) else { return None };
        let prefix = self.prefix(root);
        let mut out = Vec::new();
        for l in &j {
            let p = l.get("path").and_then(Json::as_str).unwrap_or_default();
            let Some(rel) = p.strip_prefix(prefix.as_str()) else { continue };
            let locked_by = match l.get("owner") {
                Some(o) => o.get("name").and_then(Json::as_str).unwrap_or("?").to_owned(),
                None => "?".to_owned(),
            };
            out.push(VcsFile { path: rel.to_owned(), locked_by, ..Default::default() });
        }
        Some(out)
    }
}
