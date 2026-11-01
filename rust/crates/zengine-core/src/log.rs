//! Logging. Messages are kept in a ring buffer (shown in the editor Console) and mirrored to
//! stdout / the debugger / an optional log file.
//!
//! The text output is written by a background thread, so logging never waits for the console or
//! the disk, errors included (the writer is woken at once). Crash handlers and program exits call
//! [`flush`], so what was logged before a crash or exit still reaches the file.

use std::collections::VecDeque;
use std::fs::File;
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard};
#[cfg(not(target_os = "emscripten"))]
use std::thread;
#[cfg(not(target_os = "emscripten"))]
use std::time::Duration;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum LogLevel {
    Info = 0,
    Warning = 1,
    Error = 2,
    Exception = 3,
}

impl LogLevel {
    fn tag(self) -> &'static str {
        match self {
            LogLevel::Info => "[info] ",
            LogLevel::Warning => "[warn] ",
            LogLevel::Error => "[error] ",
            LogLevel::Exception => "[exception] ",
        }
    }
    fn is_error(self) -> bool {
        matches!(self, LogLevel::Error | LogLevel::Exception)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    pub level: LogLevel,
    pub message: String,
    /// Seconds since the log started.
    pub timestamp: f64,
}

/// Entries in the log now, by level (errors include exceptions).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub info: usize,
    pub warnings: usize,
    pub errors: usize,
}

const MAX_ENTRIES: usize = 5000;

/// Whether messages are mirrored to stdout (see [`set_stdout`]).
static STDOUT: AtomicBool = AtomicBool::new(true);

struct Entries {
    entries: VecDeque<LogEntry>,
    version: u64,
    errors: u64,
    /// Version right after the last [`clear`].
    cleared_at: u64,
    by_level: [usize; 4],
}

struct Io {
    pending: String,
    queued: u64,
    written: u64,
}

struct State {
    start: Instant,
    entries: Mutex<Entries>,
    io: Mutex<Io>,
    wake: Condvar,
    #[cfg_attr(target_os = "emscripten", allow(dead_code))] // no writer thread to wait for
    drained: Condvar,
    file: Mutex<Option<File>>,
}

static STATE: LazyLock<&'static State> = LazyLock::new(|| {
    let s: &'static State = Box::leak(Box::new(State {
        start: Instant::now(),
        entries: Mutex::new(Entries {
            entries: VecDeque::new(),
            version: 0,
            errors: 0,
            cleared_at: 0,
            by_level: [0; 4],
        }),
        io: Mutex::new(Io { pending: String::new(), queued: 0, written: 0 }),
        wake: Condvar::new(),
        drained: Condvar::new(),
        file: Mutex::new(None),
    }));
    // Web builds have no threads: there [`write`] outputs right away.
    #[cfg(not(target_os = "emscripten"))]
    thread::Builder::new()
        .name("zengine-log".into())
        .spawn(move || s.run())
        .expect("failed to start the log writer thread");
    s
});

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    #[cfg(not(target_os = "emscripten"))]
    fn run(&self) {
        let mut io = lock(&self.io);
        loop {
            while io.pending.is_empty() {
                io = self.wake.wait(io).unwrap_or_else(|e| e.into_inner());
            }
            let batch = std::mem::take(&mut io.pending);
            let up_to = io.queued;
            drop(io);
            self.output(&batch);
            io = lock(&self.io);
            io.written = up_to;
            self.drained.notify_all();
        }
    }

    /// Writes `batch` to stdout, the debugger and the log file.
    fn output(&self, batch: &str) {
        if STDOUT.load(Ordering::Relaxed) {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(batch.as_bytes());
            let _ = out.flush();
        }
        #[cfg(windows)]
        output_debug_string(batch);
        if let Some(f) = lock(&self.file).as_mut() {
            let _ = f.write_all(batch.as_bytes());
            let _ = f.flush();
        }
    }

    /// Writes what is queued on the calling thread (web builds, which have no writer thread).
    #[cfg(target_os = "emscripten")]
    fn drain(&self) {
        let batch = {
            let mut io = lock(&self.io);
            io.written = io.queued;
            std::mem::take(&mut io.pending)
        };
        if !batch.is_empty() {
            self.output(&batch);
        }
    }

    /// Waits (bounded) until everything queued so far is written.
    #[cfg(target_os = "emscripten")]
    fn flush(&self) {
        self.drain();
    }

    /// Waits (bounded) until everything queued so far is written.
    #[cfg(not(target_os = "emscripten"))]
    fn flush(&self) {
        let io = lock(&self.io);
        let target = io.queued;
        self.wake.notify_one();
        let _ = self.drained.wait_timeout_while(io, Duration::from_millis(500), |io| io.written < target);
    }
}

#[cfg(windows)]
fn output_debug_string(text: &str) {
    unsafe extern "system" {
        fn OutputDebugStringW(s: *const u16);
    }
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
    unsafe { OutputDebugStringW(wide.as_ptr()) };
}

pub fn write(level: LogLevel, message: String) {
    let s = *STATE;
    let t = s.start.elapsed().as_secs_f64();
    {
        let mut io = lock(&s.io);
        io.pending.push_str(level.tag());
        io.pending.push_str(&message);
        io.pending.push('\n');
        io.queued += 1;
    }
    // Errors do not wait for the writer (a burst of them would stall the frame up to the flush timeout each):
    // the panic and crash handlers flush before the process ends.
    s.wake.notify_one();
    #[cfg(target_os = "emscripten")]
    s.drain();
    let mut e = lock(&s.entries);
    if level.is_error() {
        e.errors += 1;
    }
    e.entries.push_back(LogEntry { level, message, timestamp: t });
    e.by_level[level as usize & 3] += 1;
    if e.entries.len() > MAX_ENTRIES {
        let front = e.entries.pop_front().expect("non-empty");
        e.by_level[front.level as usize & 3] -= 1;
    }
    e.version += 1;
}

pub fn info(message: impl Into<String>) {
    write(LogLevel::Info, message.into());
}
pub fn warn(message: impl Into<String>) {
    write(LogLevel::Warning, message.into());
}
pub fn error(message: impl Into<String>) {
    write(LogLevel::Error, message.into());
}

/// Snapshot access for UI.
pub fn snapshot() -> Vec<LogEntry> {
    lock(&STATE.entries).entries.iter().cloned().collect()
}

/// The entries and the version of the log at the same moment: the last entry was written at that version (the
/// version grows by one per entry), which numbers the entries for clients that follow the log.
pub fn snapshot_with_version() -> (Vec<LogEntry>, u64) {
    let s = lock(&STATE.entries);
    (s.entries.iter().cloned().collect(), s.version)
}

/// Increases on every change.
pub fn version() -> u64 {
    lock(&STATE.entries).version
}

/// Sentinel for a mirror that has no copy of the log yet.
pub const NO_VERSION: u64 = u64::MAX;

/// Result of [`sync`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncResult {
    /// New entries were appended; this many were dropped from the front first.
    Dropped(usize),
    /// The mirror was replaced as a whole (the log was cleared, or the copy was too old).
    Replaced,
}

/// Brings `mirror`, a copy of the log at `version` ([`NO_VERSION`]: none yet), up to date and
/// updates `version`: appends what was written since and drops what fell off the front.
pub fn sync(mirror: &mut Vec<LogEntry>, version: &mut u64) -> SyncResult {
    let s = lock(&STATE.entries);
    if *version == s.version {
        return SyncResult::Dropped(0);
    }
    let added = s.version.wrapping_sub(*version);
    if *version == NO_VERSION
        || *version > s.version
        || *version < s.cleared_at
        || added > s.entries.len() as u64
        || mirror.len() as u64 + added < s.entries.len() as u64
    {
        mirror.clear();
        mirror.extend(s.entries.iter().cloned());
        *version = s.version;
        return SyncResult::Replaced;
    }
    let added = added as usize;
    let drop = mirror.len() + added - s.entries.len();
    mirror.drain(..drop);
    mirror.extend(s.entries.iter().skip(s.entries.len() - added).cloned());
    *version = s.version;
    SyncResult::Dropped(drop)
}

pub fn count_by_level() -> Counts {
    let s = lock(&STATE.entries);
    Counts { info: s.by_level[0], warnings: s.by_level[1], errors: s.by_level[2] + s.by_level[3] }
}

/// The newest entry.
pub fn last() -> Option<LogEntry> {
    lock(&STATE.entries).entries.back().cloned()
}

pub fn clear() {
    let mut s = lock(&STATE.entries);
    s.entries.clear();
    s.by_level = [0; 4];
    s.version += 1;
    s.cleared_at = s.version;
}

/// Turns the stdout mirror on or off (tools whose stdout carries a result, like the `zengine` CLI, turn it off and
/// read [`snapshot`] instead).
pub fn set_stdout(enabled: bool) {
    STDOUT.store(enabled, Ordering::Relaxed);
}

/// Mirrors output into `path` (truncated); `None` stops writing a log file.
pub fn set_file(path: Option<&Path>) -> std::io::Result<()> {
    STATE.flush(); // earlier lines belong to the previous file
    let mut f = lock(&STATE.file);
    *f = None;
    if let Some(path) = path {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        *f = Some(File::create(path)?);
    }
    Ok(())
}

/// Waits until every message so far reached stdout and the log file.
pub fn flush() {
    STATE.flush();
}

/// Number of errors and exceptions written since start (not reset by [`clear`]); used for "Error Pause".
pub fn error_count() -> u64 {
    lock(&STATE.entries).errors
}
