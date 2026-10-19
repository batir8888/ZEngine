//! Running zengine-editor / zengine-player as child processes: finding them, streaming their log, timeouts, and
//! reading what they printed (log levels, compiler diagnostics).

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::exit::{CliError, CliResult, Diag, Kind, err};
use crate::output::Out;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Editor,
    Player,
}

impl Tool {
    pub fn file_name(self) -> String {
        let base = match self {
            Tool::Editor => "zengine-editor",
            Tool::Player => "zengine-player",
        };
        format!("{base}{}", std::env::consts::EXE_SUFFIX)
    }

    fn option(self) -> &'static str {
        match self {
            Tool::Editor => "--editor / ZENGINE_EDITOR",
            Tool::Player => "--player / ZENGINE_PLAYER",
        }
    }
}

/// `explicit` (the option or its environment variable), else next to `zengine`, else on PATH.
pub fn find_tool(tool: Tool, explicit: Option<&Path>) -> CliResult<PathBuf> {
    if let Some(p) = explicit {
        return if p.is_file() {
            Ok(std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()))
        } else {
            err(Kind::ToolMissing, format!("{} ({}) does not exist", p.display(), tool.option()))
        };
    }
    let name = tool.file_name();
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        let p = dir.join(&name);
        if p.is_file() {
            return Ok(p);
        }
    }
    if let Some(p) = which(&name) {
        return Ok(p);
    }
    err(Kind::ToolMissing, format!("{name} was not found next to zengine or on PATH; pass {}", tool.option()))
}

/// Makes this process's stdin, stdout and stderr non-inheritable before it starts a process that outlives it (the
/// editor of `editor start`). Windows hands every inheritable handle to a child, so the editor would otherwise keep
/// the caller's pipes open, and a caller reading our output to the end (an agent, a test) would wait for the editor
/// to exit.
#[cfg(windows)]
pub fn detach_std_handles() {
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: plain Win32 calls on this process's standard handles; invalid or null handles are skipped.
        unsafe {
            let h = GetStdHandle(id);
            if !h.is_null() && h != INVALID_HANDLE_VALUE {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

/// Unix children get the standard streams set for them (null) and no other descriptors (close-on-exec).
#[cfg(not(windows))]
pub fn detach_std_handles() {}

pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    /// info, warning, error, exception.
    pub level: String,
    pub text: String,
}

#[derive(Debug)]
pub struct ChildRun {
    pub code: i32,
    pub log: Vec<LogLine>,
}

impl ChildRun {
    pub fn errors(&self) -> Vec<String> {
        self.log.iter().filter(|l| l.level == "error" || l.level == "exception").map(|l| l.text.clone()).collect()
    }

    /// Compiler diagnostics anywhere in the log.
    pub fn diagnostics(&self) -> Vec<Diag> {
        let mut out: Vec<Diag> = Vec::new();
        for l in &self.log {
            for d in parse_diagnostics(&l.text) {
                if !out.contains(&d) {
                    out.push(d);
                }
            }
        }
        out
    }

    pub fn contains(&self, needle: &str) -> bool {
        self.log.iter().any(|l| l.text.contains(needle))
    }
}

/// Runs `exe args`, forwarding its output through `out` (stderr, or ndjson frames) and collecting it.
/// A run longer than `timeout` is killed (`TIMEOUT`).
pub fn run(
    out: &Out,
    exe: &Path,
    args: &[OsString],
    envs: &[(String, String)],
    timeout: Option<Duration>,
) -> CliResult<ChildRun> {
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| CliError::new(Kind::ToolMissing, format!("Cannot start {}: {e}", exe.display())))?;
    let (tx, rx) = mpsc::channel::<String>();
    let readers: Vec<_> = [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|stream| {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        })
    })
    .collect();
    drop(tx);

    let start = Instant::now();
    let mut log: Vec<LogLine> = Vec::new();
    let mut take = |line: String| {
        let (level, text, cont) = classify(&line);
        out.log(level, &line);
        match log.last_mut() {
            Some(last) if cont => {
                last.text.push('\n');
                last.text.push_str(text);
            }
            _ => log.push(LogLine { level: level.into(), text: text.into() }),
        }
    };
    let status = loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => take(line),
            Err(mpsc::RecvTimeoutError::Disconnected) => break child.wait(),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Some(t) = timeout
            && start.elapsed() > t
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CliError::new(
                Kind::Timeout,
                format!("{} did not finish within {} s and was stopped", exe.display(), t.as_secs()),
            ));
        }
    };
    while let Ok(line) = rx.try_recv() {
        take(line);
    }
    for r in readers {
        let _ = r.join();
    }
    let status = status.map_err(|e| CliError::new(Kind::Internal, e.to_string()))?;
    Ok(ChildRun { code: status.code().unwrap_or(1), log })
}

/// The level of an engine log line (`[info] `, `[warn] `, `[error] `, `[exception] `), its text, and whether it
/// continues the previous message (no prefix).
fn classify(line: &str) -> (&'static str, &str, bool) {
    for (prefix, level) in
        [("[info] ", "info"), ("[warn] ", "warning"), ("[error] ", "error"), ("[exception] ", "exception")]
    {
        if let Some(rest) = line.strip_prefix(prefix) {
            return (level, rest, false);
        }
    }
    ("info", line, true)
}

pub use crate::exit::parse_diagnostics;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics() {
        let d = crate::exit::parse_diagnostics(
            "Scripts do not compile:\nAssets/Scripts/A.cs(12,5): error CS1002: ; expected\n\
             Assets/Scripts/B.cs(3,1): warning CS0168: The variable 'x' is declared but never used\nnot (1,2): one",
        );
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].file, "Assets/Scripts/A.cs");
        assert_eq!((d[0].line, d[0].col), (12, 5));
        assert_eq!(d[0].id, "CS1002");
        assert_eq!(d[0].message, "; expected");
        assert_eq!(d[1].severity, "warning");
    }

    #[test]
    fn levels() {
        assert_eq!(classify("[error] Build failed"), ("error", "Build failed", false));
        assert_eq!(classify("[warn] x"), ("warning", "x", false));
        assert_eq!(classify("  at Foo()"), ("info", "  at Foo()", true));
    }
}
