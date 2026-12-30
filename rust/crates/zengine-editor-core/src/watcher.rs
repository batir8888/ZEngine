//! Directory change notifications on a background thread (native `ReadDirectoryChangesW` on Windows, `notify` on Unix).
//!
//! ```ignore
//! let mut w = DirectoryWatcher::default();
//! w.watch(&[assets_dir, package_dir]);
//! match w.take_changes() {
//!     None => rescan_everything(),            // events were lost
//!     Some(changed) => for p in changed { ... } // absolute paths, files and folders
//! }
//! ```

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[cfg(all(unix, not(target_os = "emscripten")))]
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

#[derive(Default)]
struct Pending {
    changes: Vec<PathBuf>,
    lost: bool,
}

#[cfg(windows)]
mod win {
    use std::ffi::{OsString, c_void};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread::{self, JoinHandle};

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, ERROR_NOTIFY_ENUM_DIR, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
        FILE_NOTIFY_CHANGE_CREATION, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
        FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects};

    use super::Pending;

    const BUF_WORDS: usize = 16 * 1024; // 64 KiB, 4-byte aligned for FILE_NOTIFY_INFORMATION.
    const NOTIFY_FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_LAST_WRITE
        | FILE_NOTIFY_CHANGE_CREATION
        | FILE_NOTIFY_CHANGE_SIZE;

    /// Sendable wrapper around a manual-reset Win32 event handle used to wake and stop the watcher thread.
    struct StopEvent(HANDLE);
    // SAFETY: Win32 event handles are kernel objects safe to signal from another thread.
    unsafe impl Send for StopEvent {}

    pub struct NativeWatcher {
        stop_event: StopEvent,
        thread: Option<JoinHandle<()>>,
    }

    impl Drop for NativeWatcher {
        fn drop(&mut self) {
            // SAFETY: `stop_event.0` is a valid event handle created in `start` and closed after the thread joins.
            unsafe {
                SetEvent(self.stop_event.0);
            }
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
            // SAFETY: watcher thread has exited; no remaining user of `stop_event`.
            unsafe {
                CloseHandle(self.stop_event.0);
            }
        }
    }

    struct Slot {
        dir: PathBuf,
        handle: HANDLE,
        event: HANDLE,
        overlapped: Box<OVERLAPPED>,
        buf: Vec<u32>,
        armed: bool,
    }

    impl Slot {
        fn arm(&mut self) -> bool {
            // SAFETY: `self.event`, `self.handle`, `self.overlapped`, and `self.buf` remain pinned in memory while
            // the overlapped request is in flight; `Slot::drop` cancels and waits before freeing them.
            unsafe {
                ResetEvent(self.event);
                *self.overlapped = std::mem::zeroed();
                self.overlapped.hEvent = self.event;
                let ok = ReadDirectoryChangesW(
                    self.handle,
                    self.buf.as_mut_ptr().cast::<c_void>(),
                    (self.buf.len() * size_of::<u32>()) as u32,
                    1, // bWatchSubtree = TRUE
                    NOTIFY_FILTER,
                    std::ptr::null_mut(),
                    &mut *self.overlapped,
                    None,
                );
                if ok != 0 || GetLastError() == ERROR_IO_PENDING {
                    self.armed = true;
                    true
                } else {
                    self.armed = false;
                    false
                }
            }
        }
    }

    impl Drop for Slot {
        fn drop(&mut self) {
            // SAFETY: cancel any in-flight overlapped ReadDirectoryChangesW and wait for completion before
            // `self.overlapped` and `self.buf` are dropped.
            unsafe {
                if self.armed {
                    CancelIoEx(self.handle, &*self.overlapped);
                    let mut transferred = 0u32;
                    let _ = GetOverlappedResult(self.handle, &*self.overlapped, &mut transferred, 1);
                    self.armed = false;
                }
                CloseHandle(self.event);
                CloseHandle(self.handle);
            }
        }
    }

    fn open_slot(dir: PathBuf) -> Option<Slot> {
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated UTF-16.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return None;
        }
        // SAFETY: manual-reset, initially non-signaled unnamed event.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            // SAFETY: `handle` is valid.
            unsafe { CloseHandle(handle) };
            return None;
        }
        let mut slot = Slot {
            dir,
            handle,
            event,
            // SAFETY: OVERLAPPED is an all-zeros valid C struct.
            overlapped: Box::new(unsafe { std::mem::zeroed() }),
            buf: vec![0u32; BUF_WORDS],
            armed: false,
        };
        if !slot.arm() {
            return None;
        }
        Some(slot)
    }

    fn parse_records(dir: &Path, buf: &[u32], bytes: usize, out: &mut Vec<PathBuf>) {
        let raw = buf.as_ptr().cast::<u8>();
        let mut offset = 0usize;
        while offset + size_of::<FILE_NOTIFY_INFORMATION>() <= bytes {
            // SAFETY: `offset` is 4-byte aligned (kernel guarantees DWORD alignment) and within `bytes`.
            let info = unsafe { &*(raw.add(offset).cast::<FILE_NOTIFY_INFORMATION>()) };
            let name_bytes = info.FileNameLength as usize;
            let name_ptr = std::ptr::addr_of!(info.FileName).cast::<u16>();
            let name_off = name_ptr as usize - raw as usize;
            if name_off + name_bytes <= bytes {
                // SAFETY: `FileName` holds `name_bytes / 2` UTF-16 code units inside `buf`.
                let slice = unsafe { std::slice::from_raw_parts(name_ptr, name_bytes / 2) };
                out.push(dir.join(OsString::from_wide(slice)));
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            offset = offset.saturating_add(info.NextEntryOffset as usize);
        }
    }

    pub fn start(
        dirs: Vec<PathBuf>,
        pending: Arc<Mutex<Pending>>,
        waker: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Option<(NativeWatcher, Vec<PathBuf>)> {
        // WaitForMultipleObjects supports at most MAXIMUM_WAIT_OBJECTS (64) handles, minus 1 for stop_event.
        let dirs: Vec<PathBuf> = dirs.into_iter().filter(|d| d.is_dir()).take(63).collect();
        if dirs.is_empty() {
            return None;
        }
        // SAFETY: manual-reset, initially non-signaled event.
        let stop_raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if stop_raw.is_null() {
            return None;
        }
        let stop_for_thread = StopEvent(stop_raw);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Vec<PathBuf>>(1);

        let thread = thread::Builder::new()
            .name("zengine-watcher".into())
            .spawn(move || {
                let stop_ev = stop_for_thread;
                let mut slots: Vec<Slot> = dirs.into_iter().filter_map(open_slot).collect();
                let watched: Vec<PathBuf> = slots.iter().map(|s| s.dir.clone()).collect();
                let _ = ready_tx.send(watched);
                if slots.is_empty() {
                    return;
                }
                let mut handles = Vec::with_capacity(slots.len() + 1);
                handles.push(stop_ev.0);
                for s in &slots {
                    handles.push(s.event);
                }
                loop {
                    // SAFETY: all handles in `handles` are valid for the loop duration.
                    let wait = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE) };
                    if wait == WAIT_OBJECT_0 {
                        break;
                    }
                    let idx = wait.wrapping_sub(WAIT_OBJECT_0 + 1) as usize;
                    if idx >= slots.len() {
                        break;
                    }
                    let slot = &mut slots[idx];
                    let mut transferred = 0u32;
                    // SAFETY: slot's overlapped request signaled completion.
                    let ok = unsafe { GetOverlappedResult(slot.handle, &*slot.overlapped, &mut transferred, 0) };
                    slot.armed = false;
                    let mut stop_loop = false;
                    {
                        let mut p = pending.lock().unwrap_or_else(|e| e.into_inner());
                        if ok == 0 {
                            // SAFETY: reading last Win32 error code on this thread.
                            let err = unsafe { GetLastError() };
                            p.lost = true;
                            if err != ERROR_NOTIFY_ENUM_DIR {
                                stop_loop = true;
                            }
                        } else if transferred == 0 {
                            p.lost = true;
                        } else {
                            parse_records(&slot.dir, &slot.buf, transferred as usize, &mut p.changes);
                        }
                    }
                    if !stop_loop && !slot.arm() {
                        pending.lock().unwrap_or_else(|e| e.into_inner()).lost = true;
                    }
                    if let Some(w) = &waker {
                        w();
                    }
                    if stop_loop {
                        break;
                    }
                }
            })
            .ok()?;

        let watched = ready_rx.recv().unwrap_or_default();
        if watched.is_empty() {
            // SAFETY: stop and close the unused event handle.
            unsafe {
                SetEvent(stop_raw);
            }
            let _ = thread.join();
            unsafe {
                CloseHandle(stop_raw);
            }
            return None;
        }
        Some((NativeWatcher { stop_event: StopEvent(stop_raw), thread: Some(thread) }, watched))
    }
}

#[cfg(windows)]
type InnerWatcher = win::NativeWatcher;
#[cfg(all(unix, not(target_os = "emscripten")))]
type InnerWatcher = RecommendedWatcher;
#[cfg(target_os = "emscripten")]
type InnerWatcher = ();

#[derive(Default)]
pub struct DirectoryWatcher {
    watcher: Option<InnerWatcher>,
    pending: Arc<Mutex<Pending>>,
    watched: Vec<PathBuf>,
    waker: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl DirectoryWatcher {
    /// Sets a callback invoked from the watcher thread whenever a file or directory changes.
    pub fn set_waker(&mut self, waker: Option<Arc<dyn Fn() + Send + Sync>>) {
        self.waker = waker;
    }

    /// Watches `dirs` recursively (replacing what was watched before). False when none of them could be opened.
    pub fn watch(&mut self, dirs: &[PathBuf]) -> bool {
        self.stop();
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = Pending::default();
        #[cfg(target_os = "emscripten")]
        {
            let _ = (dirs, &self.waker);
            false
        }
        #[cfg(windows)]
        {
            let Some((w, watched)) = win::start(dirs.to_vec(), self.pending.clone(), self.waker.clone()) else {
                return false;
            };
            self.watched = watched;
            self.watcher = Some(w);
            true
        }
        #[cfg(all(unix, not(target_os = "emscripten")))]
        self.watch_unix(dirs)
    }

    #[cfg(all(unix, not(target_os = "emscripten")))]
    fn watch_unix(&mut self, dirs: &[PathBuf]) -> bool {
        let pending = self.pending.clone();
        let waker = self.waker.clone();
        let handler = move |res: notify::Result<notify::Event>| {
            let mut should_wake = false;
            {
                let mut p = pending.lock().unwrap_or_else(|e| e.into_inner());
                match res {
                    Ok(ev) => {
                        if ev.need_rescan() {
                            p.lost = true;
                            should_wake = true;
                        }
                        if !matches!(ev.kind, EventKind::Access(_)) {
                            p.changes.extend(ev.paths);
                            should_wake = true;
                        }
                    }
                    Err(_) => {
                        p.lost = true;
                        should_wake = true;
                    }
                }
            }
            if should_wake && let Some(w) = &waker {
                w();
            }
        };
        let Ok(mut w) = notify::recommended_watcher(handler) else { return false };
        for d in dirs.iter().filter(|d| d.is_dir()) {
            if w.watch(d, RecursiveMode::Recursive).is_ok() {
                self.watched.push(d.clone());
            }
        }
        if self.watched.is_empty() {
            return false;
        }
        self.watcher = Some(w);
        true
    }

    pub fn stop(&mut self) {
        self.watcher = None;
        self.watched.clear();
    }

    pub fn active(&self) -> bool {
        self.watcher.is_some()
    }

    pub fn watched(&self) -> &[PathBuf] {
        &self.watched
    }

    /// True when the watcher thread has queued file changes or a rescan flag since the last [`Self::take_changes`].
    pub fn has_pending(&self) -> bool {
        let p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        p.lost || !p.changes.is_empty()
    }

    /// The paths changed since the last call (created, deleted, renamed or written; duplicates possible), or
    /// `None` when changes may have been missed: the caller should then rescan everything.
    pub fn take_changes(&self) -> Option<Vec<PathBuf>> {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let changes = std::mem::take(&mut p.changes);
        if std::mem::take(&mut p.lost) { None } else { Some(changes) }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn watcher_reports_new_and_nested_files() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let woke = Arc::new(AtomicUsize::new(0));
        let woke_c = woke.clone();
        let mut w = DirectoryWatcher::default();
        w.set_waker(Some(Arc::new(move || {
            woke_c.fetch_add(1, Ordering::Relaxed);
        })));
        assert!(w.watch(&[dir.path().to_path_buf()]));
        assert!(w.active());
        std::fs::write(dir.path().join("new.txt"), "x").unwrap();
        std::fs::write(sub.join("nested.txt"), "y").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = Vec::new();
        while Instant::now() < deadline
            && !(seen.iter().any(|p: &PathBuf| p.ends_with("new.txt"))
                && seen.iter().any(|p: &PathBuf| p.ends_with("nested.txt")))
        {
            seen.extend(w.take_changes().unwrap_or_default());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(seen.iter().any(|p| p.ends_with("new.txt")), "{seen:?}");
        assert!(seen.iter().any(|p| p.ends_with("nested.txt")), "{seen:?}");
        assert!(woke.load(Ordering::Relaxed) > 0);
        assert!(!w.watch(&[dir.path().join("missing")]));
        assert!(!w.active());
    }
}
