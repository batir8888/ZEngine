//! Exclusive lock that stops two editors from opening the same project (FR-PRJ-05).

use std::fs::File;
use std::path::Path;

/// Held for as long as the object lives. The lock file `Temp/EditorLock` is opened exclusively for writing and
/// (on Windows) deleted on close, so a crashed editor never leaves a stale lock behind (the OS closes the handle).
/// On Unix it is an `flock()` that the kernel drops when the process dies; the file itself stays and is reused.
#[derive(Debug, Default)]
pub struct ProjectLock {
    file: Option<File>,
}

impl ProjectLock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the lock of the project at `project_root`.
    ///
    /// Fails when another process (or another lock object) already holds the project; the error carries the
    /// holder's process id when it can be read (0 otherwise).
    pub fn acquire(&mut self, project_root: &Path) -> Result<(), u32> {
        self.release();
        let dir = project_root.join("Temp");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("EditorLock");
        self.file = Some(imp::acquire(&file)?);
        Ok(())
    }

    pub fn release(&mut self) {
        self.file = None;
    }

    pub fn held(&self) -> bool {
        self.file.is_some()
    }

    /// Brings a top-level window of the given process to the foreground (used to point at the other editor).
    /// Always false outside Windows: there is no portable way to raise another application's window on Linux
    /// (Wayland forbids it by design).
    pub fn activate_process_window(pid: u32) -> bool {
        imp::activate_process_window(pid)
    }
}

fn parse_pid(bytes: &[u8]) -> u32 {
    // strtoul: leading digits, 0 when there are none.
    let digits: String = bytes.iter().take_while(|b| b.is_ascii_digit()).map(|&b| b as char).collect();
    digits.parse().unwrap_or(0)
}

#[cfg(windows)]
mod imp {
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, HWND, LPARAM};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE,
        SetForegroundWindow, ShowWindow,
    };

    pub fn acquire(path: &Path) -> Result<File, u32> {
        // Readers may peek at the owner's pid; nobody else may open the file for writing.
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
        let mut retries = [1, 4, 16].into_iter();
        let mut f = loop {
            let error = match options.open(path) {
                Ok(f) => break f,
                Err(e) => e.raw_os_error().unwrap_or_default() as u32,
            };
            if let Ok(mut r) = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .open(path)
            {
                let mut buf = [0u8; 31];
                if let Ok(n) = r.read(&mut buf)
                    && let owner = super::parse_pid(&buf[..n])
                    && owner != 0
                {
                    return Err(owner);
                }
            }
            // An immediately preceding probe can still be delete-pending on Windows, e.g.
            // between CLI routing and the offline write. Never proceed without the exclusive handle.
            if matches!(error, ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
                && let Some(ms) = retries.next()
            {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            } else {
                return Err(0);
            }
        };
        let _ = f.set_len(0);
        let _ = f.write_all(std::process::id().to_string().as_bytes());
        let _ = f.sync_all();
        Ok(f)
    }

    struct Ctx {
        pid: u32,
        found: HWND,
    }

    unsafe extern "system" fn enum_proc(w: HWND, lp: LPARAM) -> i32 {
        // SAFETY: `lp` is the `Ctx` passed to EnumWindows below, alive for the whole enumeration.
        let c = unsafe { &mut *(lp as *mut Ctx) };
        let mut p = 0u32;
        // SAFETY: `w` is a window handle given by EnumWindows; `p` is a valid out pointer.
        unsafe {
            GetWindowThreadProcessId(w, &mut p);
            if p == c.pid && IsWindowVisible(w) != 0 && GetWindow(w, GW_OWNER).is_null() {
                c.found = w;
                return 0;
            }
        }
        1
    }

    pub fn activate_process_window(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let mut ctx = Ctx { pid, found: std::ptr::null_mut() };
        // SAFETY: the callback only touches `ctx`, which outlives the call.
        unsafe { EnumWindows(Some(enum_proc), &mut ctx as *mut Ctx as LPARAM) };
        if ctx.found.is_null() {
            return false;
        }
        // SAFETY: `found` is a top-level window handle reported by EnumWindows.
        unsafe {
            if IsIconic(ctx.found) != 0 {
                ShowWindow(ctx.found, SW_RESTORE);
            }
            SetForegroundWindow(ctx.found) != 0
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::fs::{File, OpenOptions};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{FileExt, OpenOptionsExt};
    use std::path::Path;

    pub fn acquire(path: &Path) -> Result<File, u32> {
        // std opens with O_CLOEXEC.
        // The file is truncated below once the lock is taken; a failed acquire reads the current owner's pid.
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o644)
            .open(path)
            .map_err(|_| 0u32)?;
        // SAFETY: `f` owns a valid descriptor for the duration of the call.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let mut buf = [0u8; 31];
            let owner = match f.read_at(&mut buf, 0) {
                Ok(n) if n > 0 => super::parse_pid(&buf[..n]),
                _ => 0,
            };
            return Err(owner);
        }
        if f.set_len(0).is_ok() {
            let _ = f.write_at(std::process::id().to_string().as_bytes(), 0);
        }
        // Closing the file drops the flock; the (empty-meaning) file stays and is reused by the next acquire.
        Ok(f)
    }

    pub fn activate_process_window(_pid: u32) -> bool {
        false
    }
}
