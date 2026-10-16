//! The operating system services the editor uses (C++ `EditorPlatform.h` and `EditorUtil.h` / `.cpp`): per-user
//! data folders, the shell (open, reveal, recycle bin), relaunching the editor, native dialogs and message boxes.
//!
//! Native file dialogs and message boxes are not available through winit: [`pick_folder`] / [`pick_open_file`] /
//! [`pick_save_file`] return None and [`message_box`] logs the message and returns its default answer (see the
//! deviations in the crate docs). Editor flows that need a path offer a text field instead.

use std::path::{Path, PathBuf};

use prism_core::log_warn;

thread_local! {
    static THREAD_USER_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Overrides [`user_data_dir`] for the calling thread (tests run several editors in parallel threads of one process,
/// each with its own folder). `None` restores the default.
pub fn set_thread_user_data_dir(dir: Option<PathBuf>) {
    THREAD_USER_DIR.with_borrow_mut(|d| *d = dir);
}

/// %APPDATA%\PrismEngine (Windows), $XDG_CONFIG_HOME/PrismEngine or ~/.config/PrismEngine elsewhere. Created on
/// first use. `PRISM_EDITOR_USER_DIR` overrides it (tests, portable setups), and [`set_thread_user_data_dir`]
/// overrides both for one thread.
pub fn user_data_dir() -> PathBuf {
    let dir = user_data_dir_uncreated();
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn user_data_dir_uncreated() -> PathBuf {
    if let Some(d) = THREAD_USER_DIR.with_borrow(Clone::clone) {
        return d;
    }
    let over = prism_platform::os::get_env("PRISM_EDITOR_USER_DIR");
    if !over.is_empty() {
        return PathBuf::from(over);
    }
    #[cfg(windows)]
    {
        let appdata = prism_platform::os::get_env("APPDATA");
        if !appdata.is_empty() {
            return PathBuf::from(appdata).join("PrismEngine");
        }
        std::env::temp_dir().join("PrismEngine")
    }
    #[cfg(not(windows))]
    {
        let xdg = prism_platform::os::get_env("XDG_CONFIG_HOME");
        let base =
            if xdg.is_empty() { prism_platform::os::home_directory().join(".config") } else { PathBuf::from(xdg) };
        if base.as_os_str().is_empty() { std::env::temp_dir().join("PrismEngine") } else { base.join("PrismEngine") }
    }
}

/// Documents\Prism Projects.
pub fn default_projects_dir() -> PathBuf {
    let home = prism_platform::os::home_directory();
    let docs = home.join("Documents");
    if docs.is_dir() { docs.join("Prism Projects") } else { home.join("Prism Projects") }
}

/// A native folder picker. Not available (no dialog backend): None.
pub fn pick_folder(_title: &str) -> Option<PathBuf> {
    log_warn!("Native folder dialogs are not available in this build");
    None
}
/// A native open-file dialog filtered by one extension (without the dot). Not available: None.
pub fn pick_open_file(_title: &str, _ext: &str) -> Option<PathBuf> {
    log_warn!("Native file dialogs are not available in this build");
    None
}
/// A native save-file dialog. Not available: None.
pub fn pick_save_file(_title: &str, _default_name: &str, _ext: &str) -> Option<PathBuf> {
    log_warn!("Native file dialogs are not available in this build");
    None
}

/// Message box buttons (Win32 `MB_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buttons {
    Ok,
    OkCancel,
    YesNo,
    YesNoCancel,
}
/// Message box answers (Win32 `ID*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Ok,
    Cancel,
    Yes,
    No,
}

/// A modal message box. Without a native dialog the message is logged and the safe default is returned (OK for
/// OK, Cancel / No otherwise; the C++ Linux build answered the same when no dialog was available).
pub fn message_box(title: &str, text: &str, buttons: Buttons) -> Answer {
    log_warn!("{title}: {text}");
    match buttons {
        Buttons::Ok => Answer::Ok,
        Buttons::OkCancel => Answer::Cancel,
        Buttons::YesNo | Buttons::YesNoCancel => Answer::No,
    }
}

/// Opens a file, folder or URL with its default application.
pub fn open_with_shell(path: &Path) {
    prism_platform::os::open_with_default_app(&path.to_string_lossy());
}

/// Shows a file in the file manager.
pub fn reveal_in_explorer(path: &Path) {
    prism_platform::os::reveal_in_file_manager(path);
}

/// Moves a file or folder to the trash (recoverable delete). Windows: the Recycle Bin is not reachable without the
/// shell API, so this returns false and the caller deletes.
pub fn move_to_recycle_bin(path: &Path) -> bool {
    #[cfg(not(windows))]
    {
        // freedesktop.org Trash specification: ~/.local/share/Trash/files + info/<name>.trashinfo
        let Ok(abs) = std::path::absolute(path) else { return false };
        if !abs.exists() {
            return false;
        }
        let xdg = prism_platform::os::get_env("XDG_DATA_HOME");
        let base = if xdg.is_empty() {
            prism_platform::os::home_directory().join(".local").join("share")
        } else {
            PathBuf::from(xdg)
        };
        let trash = base.join("Trash");
        let _ = std::fs::create_dir_all(trash.join("files"));
        let _ = std::fs::create_dir_all(trash.join("info"));
        let name = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut target = trash.join("files").join(&name);
        let mut info = trash.join("info").join(format!("{name}.trashinfo"));
        let stem = Path::new(&name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = Path::new(&name).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let mut n = 2;
        while target.exists() || info.exists() {
            let cand = format!("{stem}.{n}{ext}");
            target = trash.join("files").join(&cand);
            info = trash.join("info").join(format!("{cand}.trashinfo"));
            n += 1;
        }
        let when = chrono_like_now();
        let text = format!("[Trash Info]\nPath={}\nDeletionDate={when}\n", percent_encode(&abs.to_string_lossy()));
        if std::fs::write(&info, text).is_err() {
            return false;
        }
        if std::fs::rename(&abs, &target).is_err() {
            let _ = std::fs::remove_file(&info);
            return false;
        }
        true
    }
    #[cfg(windows)]
    {
        let _ = path;
        false
    }
}

#[cfg(not(windows))]
fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(not(windows))]
fn chrono_like_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = secs / 86400;
    let rem = secs % 86400;
    let (y, m, d) = civil_from_days(days as i64);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Days since 1970-01-01 to (year, month, day) (Howard Hinnant's algorithm).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Starts another editor process with `args` (the C++ command line split into arguments).
pub fn launch_self(args: &[&str]) -> bool {
    prism_platform::os::spawn_detached(prism_platform::os::executable_path(), args)
}

/// The resident memory of the process in megabytes.
pub fn process_memory_mb() -> f64 {
    prism_platform::profiler::process_memory_mb()
}
