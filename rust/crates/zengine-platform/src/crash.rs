//! Crash reports (FR-DIA-07): a text report (plus a minidump on Windows) written locally; nothing is sent
//! anywhere. Rust panics and native crashes (unhandled SEH exceptions / fatal signals) are both reported.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use zengine_core::{files, log};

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
    zengine_core::time::format(zengine_core::time::local_now(), "%Y-%m-%d_%H-%M-%S")
}

/// Web builds: the browser reports traps in its console; panics still write a report.
#[cfg(target_os = "emscripten")]
mod native {
    use std::path::Path;

    pub type Exception = i32;
    pub const NO_EXCEPTION: Exception = 0;

    pub fn install() {}

    pub fn describe(_: Exception) -> String {
        String::new()
    }

    pub fn write_minidump(_: &Path, _: Exception) {}
}

/// Installs the process-wide handlers. Reports go to `dir` (created on demand); `app` names the program.
/// `last_chance` runs inside the handler before the process ends, e.g. to back up unsaved work.
pub fn install_crash_handler(dir: &Path, app: &str, last_chance: Option<fn()>) {
    *CONFIG.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Config { dir: dir.to_path_buf(), app: app.to_owned(), last_chance });
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        if zengine_core::panics::caught_here() {
            return; // handled by the code around it, nothing crashed
        }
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
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;

    use windows_sys::Win32::Foundation::{
        CloseHandle, EXCEPTION_ACCESS_VIOLATION, GENERIC_WRITE, INVALID_HANDLE_VALUE, S_FALSE,
    };
    use windows_sys::Win32::Storage::FileSystem::{CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_NORMAL};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        EXCEPTION_POINTERS, IsProcessSnapshotCallback, MINIDUMP_CALLBACK_INFORMATION, MINIDUMP_CALLBACK_INPUT,
        MINIDUMP_CALLBACK_OUTPUT, MINIDUMP_EXCEPTION_INFORMATION, MiniDumpWithDataSegs,
        MiniDumpWithIndirectlyReferencedMemory, MiniDumpWithThreadInfo, MiniDumpWriteDump, SetUnhandledExceptionFilter,
    };
    use windows_sys::Win32::System::Diagnostics::ProcessSnapshotting::{
        PSS_CAPTURE_FLAGS, PSS_CAPTURE_THREAD_CONTEXT, PSS_CAPTURE_THREADS, PSS_CAPTURE_VA_CLONE, PSS_CREATE_BREAKAWAY,
        PSS_CREATE_BREAKAWAY_OPTIONAL, PSS_CREATE_RELEASE_SECTION, PSS_CREATE_USE_VM_ALLOCATIONS, PssCaptureSnapshot,
        PssFreeSnapshot,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId};

    pub type Exception = *const EXCEPTION_POINTERS;
    pub const NO_EXCEPTION: Exception = std::ptr::null();

    const EXCEPTION_EXECUTE_HANDLER: i32 = 1;
    const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

    const SNAPSHOT: PSS_CAPTURE_FLAGS = PSS_CAPTURE_VA_CLONE
        | PSS_CAPTURE_THREADS
        | PSS_CAPTURE_THREAD_CONTEXT
        | PSS_CREATE_BREAKAWAY
        | PSS_CREATE_BREAKAWAY_OPTIONAL
        | PSS_CREATE_USE_VM_ALLOCATIONS
        | PSS_CREATE_RELEASE_SECTION;
    /// CONTEXT_ALL: the system headers define it by architecture.
    const THREAD_CONTEXT: u32 = if cfg!(target_arch = "aarch64") { 0x0040_001F } else { 0x0010_001F };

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

    /// Tells the dump that the process it was given is a snapshot.
    unsafe extern "system" fn snapshot_callback(
        _: *mut std::ffi::c_void,
        input: *const MINIDUMP_CALLBACK_INPUT,
        output: *mut MINIDUMP_CALLBACK_OUTPUT,
    ) -> i32 {
        // SAFETY: DbgHelp passes valid pointers.
        unsafe {
            if (*input).CallbackType == IsProcessSnapshotCallback as u32 {
                (*output).Anonymous.Status = S_FALSE;
            }
        }
        1
    }

    /// Threads, stacks and data segments: enough to see where it crashed in a debugger.
    /// Written from a snapshot: a dump of the live process suspends its other threads, and hangs for good when one of
    /// them holds a lock it needs (the heap, the loader, another dump), before the last-chance backup has run.
    pub fn write_minidump(path: &Path, info: Exception) {
        use std::os::windows::ffi::OsStrExt;
        // DbgHelp is single-threaded. The dump shows every thread, so a second report goes without one, and a crash in
        // here cannot wait for itself.
        static WRITING: Mutex<()> = Mutex::new(());
        let Ok(_only_one) = WRITING.try_lock() else { return };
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
            let callback = MINIDUMP_CALLBACK_INFORMATION {
                CallbackRoutine: Some(snapshot_callback),
                CallbackParam: std::ptr::null_mut(),
            };
            let mut snapshot = std::ptr::null_mut();
            if PssCaptureSnapshot(GetCurrentProcess(), SNAPSHOT, THREAD_CONTEXT, &mut snapshot) == 0 {
                MiniDumpWriteDump(
                    snapshot,
                    GetCurrentProcessId(),
                    f,
                    MiniDumpWithDataSegs | MiniDumpWithThreadInfo | MiniDumpWithIndirectlyReferencedMemory,
                    if info.is_null() { std::ptr::null() } else { &mei },
                    std::ptr::null(),
                    &callback,
                );
                PssFreeSnapshot(GetCurrentProcess(), snapshot);
            }
            CloseHandle(f);
        }
    }
}

/// Fatal signals, reported as the C++ handler did: crash.txt and the "pending" marker, then the default disposition
/// is restored and the signal raised again (the process ends with it, and dumps core when the system is set up for
/// it). The handler runs on an alternate stack so a stack overflow is reported too. It writes with write(2) to paths
/// built in fixed buffers from what `install` prepared; the parts that are not async-signal-safe (the log tail and
/// the last-chance callback) come last, under an alarm so a lock held by the crashed code cannot hang the process.
#[cfg(all(unix, not(target_os = "emscripten")))]
mod native {
    use std::ffi::{c_char, c_int, c_void};
    use std::fmt::{self, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::atomic::{AtomicPtr, Ordering};

    use zengine_core::log;

    /// The fatal signal number (0: none).
    pub type Exception = i32;
    pub const NO_EXCEPTION: Exception = 0;

    const SIGNALS: [c_int; 5] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGFPE, libc::SIGILL, libc::SIGABRT];
    const ALT_STACK_SIZE: usize = 1 << 16;
    /// Seconds the handler may take before SIGALRM ends the process.
    const HANDLER_TIMEOUT_S: u32 = 10;

    /// What the handler needs, prepared at install so that it does not allocate.
    struct Prepared {
        /// The reports folder, without a trailing separator.
        dir: Vec<u8>,
        app: String,
        last_chance: Option<fn()>,
    }

    /// Never freed: a handler may still be reading the previous one when the handler is installed again.
    static PREPARED: AtomicPtr<Prepared> = AtomicPtr::new(std::ptr::null_mut());

    pub fn install() {
        let prepared = {
            let c = super::CONFIG.lock().unwrap_or_else(|e| e.into_inner());
            let Some(c) = c.as_ref() else { return };
            let mut dir = c.dir.as_os_str().as_bytes().to_vec();
            while dir.len() > 1 && dir.ends_with(b"/") {
                dir.pop();
            }
            Prepared { dir, app: c.app.clone(), last_chance: c.last_chance }
        };
        PREPARED.store(Box::into_raw(Box::new(prepared)), Ordering::SeqCst);
        prime_backtrace();
        // Handlers run on their own stack so a stack overflow can still be reported. Other threads keep the
        // alternate stack the Rust runtime gave them.
        let stack: &'static mut [u8] = Box::leak(vec![0u8; ALT_STACK_SIZE].into_boxed_slice());
        // SAFETY: the alternate stack lives for the rest of the process; `handler` has the SA_SIGINFO signature.
        unsafe {
            let mut ss: libc::stack_t = std::mem::zeroed();
            ss.ss_sp = stack.as_mut_ptr().cast();
            ss.ss_size = stack.len();
            libc::sigaltstack(&ss, std::ptr::null_mut());
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = handler as *const () as libc::sighandler_t;
            sa.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK | libc::SA_NODEFER;
            libc::sigemptyset(&mut sa.sa_mask);
            for sig in SIGNALS {
                libc::sigaction(sig, &sa, std::ptr::null_mut());
            }
        }
    }

    extern "C" fn handler(sig: c_int, info: *mut libc::siginfo_t, _: *mut c_void) {
        if super::IN_HANDLER.swap(true, Ordering::SeqCst) {
            // SAFETY: _exit is async-signal-safe.
            unsafe { libc::_exit(128 + sig) }; // crashed while reporting
        }
        // SAFETY: alarm is async-signal-safe; SIGALRM's default action ends the process if reporting hangs.
        unsafe { libc::alarm(HANDLER_TIMEOUT_S) };
        // SAFETY: set by `install` and never freed.
        if let Some(p) = unsafe { PREPARED.load(Ordering::SeqCst).as_ref() } {
            // SAFETY: with SA_SIGINFO the kernel passes a valid siginfo_t (null checked anyway).
            let address = if info.is_null() { std::ptr::null_mut() } else { unsafe { fault_address(&*info) } };
            report(p, sig, address);
            if let Some(f) = p.last_chance {
                let _ = std::panic::catch_unwind(f);
            }
        }
        // Terminate with the original signal (and a core dump when the system is set up for it).
        // SAFETY: plain libc calls; SA_NODEFER lets the raised signal through at once.
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe fn fault_address(info: &libc::siginfo_t) -> *mut c_void {
        // SAFETY: the fatal signals handled here all carry an address.
        unsafe { info.si_addr() }
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    unsafe fn fault_address(info: &libc::siginfo_t) -> *mut c_void {
        info.si_addr
    }

    fn report(p: &Prepared, sig: c_int, address: *mut c_void) {
        let mut stamp_buf = [0u8; 32];
        let stamp = timestamp(&mut stamp_buf);
        make_dirs(&p.dir);
        let mut folder = CPath::default();
        for i in 1.. {
            folder.clear();
            folder.push(&p.dir);
            folder.push(b"/");
            folder.push(stamp.as_bytes());
            if i > 1 {
                let _ = write!(folder, "_{i}");
            }
            // SAFETY: NUL-terminated path.
            if unsafe { libc::mkdir(folder.as_ptr(), 0o755) } == 0 {
                break;
            }
            if std::io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) || i >= 100 {
                return;
            }
        }

        let Some(mut out) = Fd::create(&folder, b"/crash.txt") else { return };
        let _ = write!(
            out,
            "{} crash report\nTime: {stamp}\nReason: unhandled signal\nSignal: {} at address {address:p}\n",
            p.app,
            signal_name(sig)
        );
        write_stack(&mut out);
        let _ = writeln!(out, "Working set: {} MB", resident_mb());
        drop(Fd::create(&folder, b"/pending")); // shown to the user on the next start

        // Not async-signal-safe (locks, allocation): kept for last, under the alarm.
        let _ = out.write_str("\nLast log messages:\n");
        log::flush();
        let entries = log::snapshot();
        for e in &entries[entries.len().saturating_sub(40)..] {
            let _ = writeln!(out, "{}", e.message);
        }
    }

    fn signal_name(sig: c_int) -> &'static str {
        match sig {
            libc::SIGSEGV => "SIGSEGV (invalid memory access)",
            libc::SIGBUS => "SIGBUS (bus error)",
            libc::SIGFPE => "SIGFPE (arithmetic exception)",
            libc::SIGILL => "SIGILL (illegal instruction)",
            libc::SIGABRT => "SIGABRT (abort)",
            _ => "signal",
        }
    }

    /// The local time as "yyyy-mm-dd_hh-mm-ss", like the panic path's folder names.
    fn timestamp(buf: &mut [u8; 32]) -> &str {
        // SAFETY: valid out-pointers; strftime writes at most `buf.len()` bytes and returns the length.
        let n = unsafe {
            let t = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&t, &mut tm);
            libc::strftime(buf.as_mut_ptr().cast(), buf.len(), c"%Y-%m-%d_%H-%M-%S".as_ptr(), &tm)
        };
        std::str::from_utf8(&buf[..n]).unwrap_or("crash")
    }

    /// Creates `dir` and its parents (errors are ignored: the report folder's mkdir reports them).
    fn make_dirs(dir: &[u8]) {
        let mut path = CPath::default();
        for (i, &b) in dir.iter().enumerate() {
            if b == b'/' && i > 0 {
                // SAFETY: NUL-terminated path.
                unsafe { libc::mkdir(path.as_ptr(), 0o755) };
            }
            path.push(&[b]);
        }
        // SAFETY: NUL-terminated path.
        unsafe { libc::mkdir(path.as_ptr(), 0o755) };
    }

    /// Resident memory from /proc/self/statm (pages of 4 KiB, as `profiler::process_memory_mb`); 0 if unknown.
    fn resident_mb() -> u64 {
        let mut buf = [0u8; 128];
        // SAFETY: NUL-terminated path; `read` writes at most `buf.len()` bytes.
        let n = unsafe {
            let fd = libc::open(c"/proc/self/statm".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
            if fd < 0 {
                return 0;
            }
            let n = libc::read(fd, buf.as_mut_ptr().cast(), buf.len());
            libc::close(fd);
            n.max(0) as usize
        };
        let text = std::str::from_utf8(&buf[..n]).unwrap_or("");
        let pages: u64 = text.split_ascii_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
        pages * 4096 / (1024 * 1024)
    }

    /// The crashing thread's stack: module + offset, and the function name where the dynamic symbol table has one.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn write_stack(out: &mut Fd) {
        let mut frames = [std::ptr::null_mut::<c_void>(); 64];
        // SAFETY: `frames` holds 64 entries.
        let n = unsafe { libc::backtrace(frames.as_mut_ptr(), frames.len() as c_int) };
        if n <= 0 {
            return;
        }
        let _ = out.write_str("Stack:\n");
        for &pc in &frames[..n as usize] {
            // SAFETY: `info` is a writable Dl_info; the strings it points to belong to the loaded module.
            let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
            if unsafe { libc::dladdr(pc, &mut info) } == 0 || info.dli_fname.is_null() {
                let _ = writeln!(out, "  {pc:p}");
                continue;
            }
            let path = unsafe { std::ffi::CStr::from_ptr(info.dli_fname) }.to_bytes();
            let module = std::str::from_utf8(path.rsplit(|&b| b == b'/').next().unwrap_or(path)).unwrap_or("?");
            if info.dli_sname.is_null() {
                let _ = writeln!(out, "  {module}+0x{:X}", pc as usize - info.dli_fbase as usize);
            } else {
                let name = unsafe { std::ffi::CStr::from_ptr(info.dli_sname) }.to_str().unwrap_or("?");
                let _ = writeln!(out, "  {module}!{name}+0x{:X}", pc as usize - info.dli_saddr as usize);
            }
        }
    }

    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    fn write_stack(_: &mut Fd) {}

    /// glibc loads the unwinder on the first `backtrace` call; do that now rather than inside the handler.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn prime_backtrace() {
        let mut frames = [std::ptr::null_mut::<c_void>(); 1];
        // SAFETY: `frames` holds one entry.
        unsafe { libc::backtrace(frames.as_mut_ptr(), 1) };
    }

    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    fn prime_backtrace() {}

    /// A NUL-terminated path in a fixed buffer (longer paths are cut).
    struct CPath {
        buf: [u8; 1024],
        len: usize,
    }

    impl Default for CPath {
        fn default() -> Self {
            Self { buf: [0; 1024], len: 0 }
        }
    }

    impl CPath {
        fn clear(&mut self) {
            self.len = 0;
            self.buf[0] = 0;
        }

        fn push(&mut self, s: &[u8]) {
            let n = s.len().min(self.buf.len() - 1 - self.len);
            self.buf[self.len..self.len + n].copy_from_slice(&s[..n]);
            self.len += n;
            self.buf[self.len] = 0;
        }

        fn as_ptr(&self) -> *const c_char {
            self.buf.as_ptr().cast()
        }
    }

    impl Write for CPath {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.push(s.as_bytes());
            Ok(())
        }
    }

    /// A file written with write(2); closed on drop.
    struct Fd(c_int);

    impl Fd {
        fn create(folder: &CPath, name: &[u8]) -> Option<Fd> {
            let mut path = CPath { buf: folder.buf, len: folder.len };
            path.push(name);
            // SAFETY: NUL-terminated path.
            let fd = unsafe {
                libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_CLOEXEC, 0o644)
            };
            (fd >= 0).then_some(Fd(fd))
        }
    }

    impl Write for Fd {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            let mut rest = s.as_bytes();
            while !rest.is_empty() {
                // SAFETY: `rest` is a valid byte slice.
                let n = unsafe { libc::write(self.0, rest.as_ptr().cast(), rest.len()) };
                if n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                if n <= 0 {
                    return Err(fmt::Error);
                }
                rest = &rest[n as usize..];
            }
            Ok(())
        }
    }

    impl Drop for Fd {
        fn drop(&mut self) {
            // SAFETY: the descriptor was opened by `create` and is closed once.
            unsafe { libc::close(self.0) };
        }
    }

    pub fn describe(sig: Exception) -> String {
        if sig == 0 { String::new() } else { format!("Signal: {}\n", signal_name(sig)) }
    }

    /// No minidump outside Windows: a core dump (when the system is set up for it) plays that role.
    pub fn write_minidump(_: &Path, _: Exception) {}
}
