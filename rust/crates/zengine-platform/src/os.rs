//! Small operating-system helpers shared by the engine and the editor (Windows and Linux).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(not(target_os = "emscripten"))]
pub use libloading::Library;

/// Web builds load no shared libraries.
#[cfg(target_os = "emscripten")]
pub struct Library;

/// Full path of the running executable.
pub fn executable_path() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

/// Value of an environment variable; empty when unset or not valid Unicode.
pub fn get_env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

/// The user's home directory (USERPROFILE / HOME); empty when unknown.
pub fn home_directory() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

/// The per-user data folder of the editor (not created): `ZENGINE_EDITOR_USER_DIR`, else %APPDATA%\ZEngine
/// (Windows), $XDG_CONFIG_HOME/ZEngine or ~/.config/ZEngine elsewhere.
pub fn user_data_dir() -> PathBuf {
    let over = get_env("ZENGINE_EDITOR_USER_DIR");
    if !over.is_empty() {
        return PathBuf::from(over);
    }
    #[cfg(windows)]
    {
        let appdata = get_env("APPDATA");
        if !appdata.is_empty() {
            return PathBuf::from(appdata).join("ZEngine");
        }
        std::env::temp_dir().join("ZEngine")
    }
    #[cfg(not(windows))]
    {
        let xdg = get_env("XDG_CONFIG_HOME");
        let base = if xdg.is_empty() { home_directory().join(".config") } else { PathBuf::from(xdg) };
        if base.as_os_str().is_empty() { std::env::temp_dir().join("ZEngine") } else { base.join("ZEngine") }
    }
}

/// Milliseconds since the machine started (monotonic).
#[cfg(windows)]
pub fn tick_count_ms() -> u64 {
    // SAFETY: no preconditions.
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

/// Milliseconds since this process first asked (monotonic).
#[cfg(not(windows))]
pub fn tick_count_ms() -> u64 {
    use std::sync::LazyLock;
    use std::time::Instant;
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64
}

/// Keeps Windows from running this process in its power-saving mode (EcoQoS: efficiency cores, low clocks), which it
/// otherwise picks for windows that are not in the foreground or are hidden. Games and benchmarks ask for it.
#[cfg(windows)]
pub fn disable_power_throttling() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
    };
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0, // controlled and off
    };
    // SAFETY: a valid pseudo handle and a state of the size passed.
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

#[cfg(not(windows))]
pub fn disable_power_throttling() {}

/// Identifier of this process.
pub fn process_id() -> u32 {
    std::process::id()
}

/// Starts a program without waiting for it (no console window, output discarded).
pub fn spawn_detached(exe: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> bool {
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    match cmd.spawn() {
        Ok(mut child) => {
            // Reap it in the background so no zombie is left behind.
            std::thread::spawn(move || child.wait());
            true
        }
        Err(_) => false,
    }
}

/// Opens a file, folder or URL with the system's default handler (ShellExecute / xdg-open).
#[cfg(windows)]
pub fn open_with_default_app(target: &str) -> bool {
    shell_execute("open", target, None)
}

#[cfg(not(windows))]
pub fn open_with_default_app(target: &str) -> bool {
    spawn_detached("xdg-open", &[target])
}

/// Shows a file in the system file manager (selected where the platform supports it).
#[cfg(windows)]
pub fn reveal_in_file_manager(path: &Path) -> bool {
    shell_execute("open", "explorer.exe", Some(&format!("/select,\"{}\"", path.display())))
}

#[cfg(not(windows))]
pub fn reveal_in_file_manager(path: &Path) -> bool {
    // xdg-open has no "select this file"; the containing folder is the portable equivalent.
    let dir = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
    spawn_detached("xdg-open", &[&dir.to_string_lossy()])
}

#[cfg(windows)]
fn shell_execute(verb: &str, file: &str, params: Option<&str>) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (verb, file) = (wide(verb), wide(file));
    let params = params.map(wide);
    // SAFETY: all strings are NUL-terminated and live across the call.
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    r as isize > 32
}

/// A loaded shared library (LoadLibrary / dlopen). Web builds have none.
#[cfg(target_os = "emscripten")]
pub fn load_shared_library(_: &Path) -> Option<Library> {
    None
}

/// A loaded shared library (LoadLibrary / dlopen).
#[cfg(not(target_os = "emscripten"))]
pub fn load_shared_library(path: &Path) -> Option<Library> {
    // SAFETY: loading runs the library's initialisers; callers only load the engine's own native plugins
    // and the .NET host, as the C++ engine did.
    unsafe { Library::new(path).ok() }
}
