//! Crash reports (FR-DIA-07): a text report (plus a minidump on Windows) written locally; nothing is sent
//! anywhere. Rust panics and native crashes (unhandled SEH exceptions / fatal signals) are both reported.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use prism_core::{files, log};

#[derive(Clone, Debug, PartialEq)]
pub struct CrashReport {
    /// `<dir>/<yyyy-mm-dd_hh-mm-ss>`
    pub folder: PathBuf,
    /// First lines of crash.txt.
    pub summary: String,
}

struct Config {
    dir: PathBuf,
    app: String,
    last_chance: Option<fn()>,
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);
static IN_HANDLER: AtomicBool = AtomicBool::new(false);

fn timestamp() -> String {
    chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string()
}

/// Installs the process-wide handlers. Reports go to `dir` (created on demand); `app` names the program.
/// `last_chance` runs inside the handler before the process ends, e.g. to back up unsaved work.
pub fn install_crash_handler(dir: &Path, app: &str, last_chance: Option<fn()>) {
    *CONFIG.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Config { dir: dir.to_path_buf(), app: app.to_owned(), last_chance });
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        if IN_HANDLER.swap(true, Ordering::SeqCst) {
            return; // panicked while reporting
        }
        let reason = match info.payload().downcast_ref::<&str>() {
            Some(s) => (*s).to_owned(),
            None => info.payload().downcast_ref::<String>().cloned().unwrap_or_else(|| "panic".into()),
        };
        let location = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
        let detail = format!("Panic: {reason}{location}\n");
        let (dir, app, last) = {
            let c = CONFIG.lock().unwrap_or_else(|e| e.into_inner());
            match c.as_ref() {
                Some(c) => (c.dir.clone(), c.app.clone(), c.last_chance),
                None => return,
            }
        };
        write(&dir, &app, "panic", &detail, native::NO_EXCEPTION);
        if let Some(f) = last {
            f();
        }
        IN_HANDLER.store(false, Ordering::SeqCst);
    }));
    native::install();
}

/// Reports not yet acknowledged by the user (shown once, then marked as seen), oldest first.
pub fn pending_crash_reports(dir: &Path) -> Vec<CrashReport> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<CrashReport> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join("pending").exists())
        .map(|folder| {
            let text = files::read_text_file(folder.join("crash.txt")).unwrap_or_default();
            let summary = text.split("\nLast log messages:").next().unwrap_or_default().to_owned();
            CrashReport { folder, summary }
        })
        .collect();
    out.sort_by(|a, b| a.folder.cmp(&b.folder));
    out
}

pub fn acknowledge_crash_reports(dir: &Path) {
    for r in pending_crash_reports(dir) {
        let _ = std::fs::remove_file(r.folder.join("pending"));
    }
}

/// Writes a report for the current process without crashing (used by tests and "report a problem").
pub fn write_crash_report(dir: &Path, app: &str, reason: &str) -> CrashReport {
    write(dir, app, reason, "", native::NO_EXCEPTION)
}

fn write(dir: &Path, app: &str, reason: &str, detail: &str, exception: native::Exception) -> CrashReport {
    let stamp = timestamp();
    let mut folder = dir.join(&stamp);
    let mut i = 2;
    while folder.exists() {
        folder = dir.join(format!("{stamp}_{i}"));
        i += 1;
    }
    let _ = std::fs::create_dir_all(&folder);
    native::write_minidump(&folder.join("crash.dmp"), exception);

    let mut text = format!("{app} crash report\nTime: {stamp}\nReason: {reason}\n{detail}");
    text += &native::describe(exception);
    let bt = std::backtrace::Backtrace::force_capture().to_string();
    if !bt.is_empty() {
        text += "Stack:\n";
        text += &bt;
        if !text.ends_with('\n') {
            text.push('\n');
        }
    }
    text += &format!("Working set: {} MB\n", crate::profiler::process_memory_mb() as i64);
    let summary = text.clone();
    text += "\nLast log messages:\n";
    log::flush();
    let entries = log::snapshot();
    for e in &entries[entries.len().saturating_sub(40)..] {
        text += &e.message;
        text.push('\n');
    }
    let _ = files::write_text_file(folder.join("crash.txt"), &text);
    let _ = files::write_text_file(folder.join("pending"), ""); // shown to the user on the next start
    CrashReport { folder, summary }
}

#[cfg(windows)]
mod native {
    use std::path::Path;
    use std::sync::atomic::Ordering;

    use windows_sys::Win32::Foundation::{
        CloseHandle, EXCEPTION_ACCESS_VIOLATION, GENERIC_WRITE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        EXCEPTION_POINTERS, MINIDUMP_EXCEPTION_INFORMATION, MiniDumpWithDataSegs,
        MiniDumpWithIndirectlyReferencedMemory, MiniDumpWithThreadInfo, MiniDumpWriteDump, SetUnhandledExceptionFilter,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId};

    pub type Exception = *const EXCEPTION_POINTERS;
    pub const NO_EXCEPTION: Exception = std::ptr::null();

    const EXCEPTION_EXECUTE_HANDLER: i32 = 1;
    const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

    pub fn install() {
        // SAFETY: `handler` has the required signature and stays valid for the life of the process.
        unsafe { SetUnhandledExceptionFilter(Some(handler)) };
    }

    unsafe extern "system" fn handler(info: *const EXCEPTION_POINTERS) -> i32 {
        if super::IN_HANDLER.swap(true, Ordering::SeqCst) {
            return EXCEPTION_CONTINUE_SEARCH; // crashed while reporting
        }
        let cfg = super::CONFIG
            .try_lock()
            .ok()
            .and_then(|c| c.as_ref().map(|c| (c.dir.clone(), c.app.clone(), c.last_chance)));
        if let Some((dir, app, last)) = cfg {
            super::write(&dir, &app, "unhandled exception", "", info);
            if let Some(f) = last {
                let _ = std::panic::catch_unwind(f);
            }
        }
        EXCEPTION_EXECUTE_HANDLER // terminate without the system error dialog
    }

    fn code_name(code: i32) -> &'static str {
        match code as u32 {
            c if c == EXCEPTION_ACCESS_VIOLATION as u32 => "EXCEPTION_ACCESS_VIOLATION",
            0xC00000FD => "EXCEPTION_STACK_OVERFLOW",
            0xC000001D => "EXCEPTION_ILLEGAL_INSTRUCTION",
            0xC0000094 => "EXCEPTION_INT_DIVIDE_BY_ZERO",
            0xC000008C => "EXCEPTION_ARRAY_BOUNDS_EXCEEDED",
            0xC0000409 => "STATUS_STACK_BUFFER_OVERRUN",
            0xE06D7363 => "C++ exception",
            _ => "exception",
        }
    }

    pub fn describe(info: Exception) -> String {
        // SAFETY: the system passes valid exception pointers to the filter; null means "no exception".
        let Some(rec) = (unsafe { info.as_ref() }).and_then(|i| unsafe { i.ExceptionRecord.as_ref() }) else {
            return String::new();
        };
        format!(
            "Exception: 0x{:08X} {} at {:p}\n",
            rec.ExceptionCode as u32,
            code_name(rec.ExceptionCode),
            rec.ExceptionAddress
        )
    }

    /// Threads, stacks and data segments: enough to see where it crashed in a debugger.
    pub fn write_minidump(path: &Path, info: Exception) {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: plain Win32 calls with valid arguments; the handle is closed below.
        unsafe {
            let f = CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE,
                0,
                std::ptr::null(),
                CREATE_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            );
            if f == INVALID_HANDLE_VALUE {
                return;
            }
            let mei = MINIDUMP_EXCEPTION_INFORMATION {
                ThreadId: GetCurrentThreadId(),
                ExceptionPointers: info as *mut _,
                ClientPointers: 0,
            };
            MiniDumpWriteDump(
                GetCurrentProcess(),
                GetCurrentProcessId(),
                f,
                MiniDumpWithDataSegs | MiniDumpWithThreadInfo | MiniDumpWithIndirectlyReferencedMemory,
                if info.is_null() { std::ptr::null() } else { &mei },
                std::ptr::null(),
                std::ptr::null(),
            );
            CloseHandle(f);
        }
    }
}

#[cfg(not(windows))]
mod native {
    use std::path::Path;

    /// The fatal signal number (0: none).
    pub type Exception = i32;
    pub const NO_EXCEPTION: Exception = 0;

    pub fn install() {
        // Fatal signals are left to the default handler (core dump); Rust code reports through the panic hook.
        // Native crashes inside the .NET runtime are reported by the runtime itself.
    }

    pub fn describe(sig: Exception) -> String {
        if sig == 0 { String::new() } else { format!("Signal: {sig}\n") }
    }

    pub fn write_minidump(_: &Path, _: Exception) {}
}
