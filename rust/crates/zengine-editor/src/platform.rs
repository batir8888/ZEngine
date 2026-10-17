//! The operating system services the editor uses (C++ `EditorPlatform.h` and `EditorUtil.h` / `.cpp`): per-user
//! data folders, the shell (open, reveal, recycle bin), relaunching the editor, native dialogs and message boxes.
//!
//! Native file dialogs and message boxes go through `rfd` (the system dialogs on Windows and macOS, the XDG desktop
//! portal on Linux). They are modal to the editor window registered with [`set_dialog_owner`]; without one (a
//! headless editor, tests) nothing is shown: pickers return None and [`message_box`] logs the message and returns
//! its safe default answer, so automation never blocks on a dialog.

use std::path::{Path, PathBuf};

use std::sync::Weak;

use zengine_core::log_warn;
use zengine_platform::window::NativeWindow;

thread_local! {
    static THREAD_USER_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    // Weak: the window must not live on in a thread-local until process exit.
    static DIALOG_OWNER: std::cell::RefCell<Option<Weak<NativeWindow>>> = const { std::cell::RefCell::new(None) };
}

/// The window native dialogs are modal to; None (the default) turns native dialogs off.
pub fn set_dialog_owner(window: Option<&std::sync::Arc<NativeWindow>>) {
    DIALOG_OWNER.with_borrow_mut(|o| *o = window.map(std::sync::Arc::downgrade));
}

fn dialog_owner() -> Option<std::sync::Arc<NativeWindow>> {
    DIALOG_OWNER.with_borrow(|o| o.as_ref().and_then(Weak::upgrade))
}

/// "png" / "zip;*.tgz;*.tar.gz" (the C++ filter spelling) to extensions without dots.
fn split_extensions(ext: &str) -> Vec<String> {
    ext.split(';')
        .map(|e| e.trim().trim_start_matches('*').trim_start_matches('.').to_string())
        .filter(|e| !e.is_empty())
        .collect()
}

fn file_dialog(owner: &NativeWindow, title: &str, ext: &str) -> rfd::FileDialog {
    let mut d = rfd::FileDialog::new().set_title(title).set_parent(owner);
    let exts = split_extensions(ext);
    if !exts.is_empty() {
        d = d.add_filter(exts.join(", "), &exts);
    }
    d
}

/// Overrides [`user_data_dir`] for the calling thread (tests run several editors in parallel threads of one process,
/// each with its own folder). `None` restores the default.
pub fn set_thread_user_data_dir(dir: Option<PathBuf>) {
    THREAD_USER_DIR.with_borrow_mut(|d| *d = dir);
}

/// %APPDATA%\ZEngine (Windows), $XDG_CONFIG_HOME/ZEngine or ~/.config/ZEngine elsewhere. Created on
/// first use. `ZENGINE_EDITOR_USER_DIR` overrides it (tests, portable setups), and [`set_thread_user_data_dir`]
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
    let over = zengine_platform::os::get_env("ZENGINE_EDITOR_USER_DIR");
    if !over.is_empty() {
        return PathBuf::from(over);
    }
    #[cfg(windows)]
    {
        let appdata = zengine_platform::os::get_env("APPDATA");
        if !appdata.is_empty() {
            return PathBuf::from(appdata).join("ZEngine");
        }
        std::env::temp_dir().join("ZEngine")
    }
    #[cfg(not(windows))]
    {
        let xdg = zengine_platform::os::get_env("XDG_CONFIG_HOME");
        let base =
            if xdg.is_empty() { zengine_platform::os::home_directory().join(".config") } else { PathBuf::from(xdg) };
        if base.as_os_str().is_empty() { std::env::temp_dir().join("ZEngine") } else { base.join("ZEngine") }
    }
}

/// Documents\ZEngine Projects.
pub fn default_projects_dir() -> PathBuf {
    let home = zengine_platform::os::home_directory();
    let docs = home.join("Documents");
    if docs.is_dir() { docs.join("ZEngine Projects") } else { home.join("ZEngine Projects") }
}

/// A native folder picker. None when cancelled or when native dialogs are off.
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    let owner = dialog_owner()?;
    rfd::FileDialog::new().set_title(title).set_parent(&*owner).pick_folder()
}
/// A native open-file dialog filtered by an extension without the dot ("zip;*.tgz" for several).
pub fn pick_open_file(title: &str, ext: &str) -> Option<PathBuf> {
    let owner = dialog_owner()?;
    file_dialog(&owner, title, ext).pick_file()
}
/// A native save-file dialog; the first extension of the filter is appended when the name has none.
pub fn pick_save_file(title: &str, default_name: &str, ext: &str) -> Option<PathBuf> {
    let owner = dialog_owner()?;
    let mut d = file_dialog(&owner, title, ext);
    if !default_name.is_empty() {
        d = d.set_file_name(default_name);
    }
    let mut path = d.save_file()?;
    if path.extension().is_none()
        && let Some(first) = split_extensions(ext).first()
    {
        path.set_extension(first);
    }
    Some(path)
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

/// A modal message box. With native dialogs off the message is logged and the safe default is returned (OK for
/// OK, Cancel / No otherwise; the C++ Linux build answered the same when no dialog was available).
pub fn message_box(title: &str, text: &str, buttons: Buttons) -> Answer {
    if let Some(owner) = dialog_owner() {
        let kind = match buttons {
            Buttons::Ok => rfd::MessageButtons::Ok,
            Buttons::OkCancel => rfd::MessageButtons::OkCancel,
            Buttons::YesNo => rfd::MessageButtons::YesNo,
            Buttons::YesNoCancel => rfd::MessageButtons::YesNoCancel,
        };
        let answer = rfd::MessageDialog::new()
            .set_title(title)
            .set_description(text)
            .set_buttons(kind)
            .set_parent(&*owner)
            .show();
        return match answer {
            rfd::MessageDialogResult::Ok => Answer::Ok,
            rfd::MessageDialogResult::Yes => Answer::Yes,
            rfd::MessageDialogResult::No => Answer::No,
            rfd::MessageDialogResult::Cancel | rfd::MessageDialogResult::Custom(_) => Answer::Cancel,
        };
    }
    log_warn!("{title}: {text}");
    match buttons {
        Buttons::Ok => Answer::Ok,
        Buttons::OkCancel => Answer::Cancel,
        Buttons::YesNo | Buttons::YesNoCancel => Answer::No,
    }
}

/// Opens a file, folder or URL with its default application.
pub fn open_with_shell(path: &Path) {
    zengine_platform::os::open_with_default_app(&path.to_string_lossy());
}

/// Shows a file in the file manager.
pub fn reveal_in_explorer(path: &Path) {
    zengine_platform::os::reveal_in_file_manager(path);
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
        let xdg = zengine_platform::os::get_env("XDG_DATA_HOME");
        let base = if xdg.is_empty() {
            zengine_platform::os::home_directory().join(".local").join("share")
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

/// Seconds since 1970-01-01 (UTC) as local time in a strftime `format` (C++ `localtime_s` + `strftime`).
pub fn local_time_text(secs: i64, format: &str) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(secs, 0) {
        chrono::LocalResult::Single(t) | chrono::LocalResult::Ambiguous(t, _) => t.format(format).to_string(),
        chrono::LocalResult::None => String::new(),
    }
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
    zengine_platform::os::spawn_detached(zengine_platform::os::executable_path(), args)
}

/// The resident memory of the process in megabytes.
pub fn process_memory_mb() -> f64 {
    zengine_platform::profiler::process_memory_mb()
}
