//! Directory change notifications on a background thread (ReadDirectoryChangesW / inotify via `notify`).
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

#[cfg(not(target_os = "emscripten"))]
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

/// Web builds have no file system to watch: nothing is ever watched.
#[cfg(target_os = "emscripten")]
type RecommendedWatcher = ();

#[derive(Default)]
struct Pending {
    changes: Vec<PathBuf>,
    lost: bool,
}

#[derive(Default)]
pub struct DirectoryWatcher {
    watcher: Option<RecommendedWatcher>,
    pending: Arc<Mutex<Pending>>,
    watched: Vec<PathBuf>,
}

impl DirectoryWatcher {
    /// Watches `dirs` recursively (replacing what was watched before). False when none of them could be opened.
    pub fn watch(&mut self, dirs: &[PathBuf]) -> bool {
        self.stop();
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = Pending::default();
        #[cfg(target_os = "emscripten")]
        {
            let _ = dirs;
            false
        }
        #[cfg(not(target_os = "emscripten"))]
        self.watch_native(dirs)
    }

    #[cfg(not(target_os = "emscripten"))]
    fn watch_native(&mut self, dirs: &[PathBuf]) -> bool {
        let pending = self.pending.clone();
        let handler = move |res: notify::Result<notify::Event>| {
            let mut p = pending.lock().unwrap_or_else(|e| e.into_inner());
            match res {
                Ok(ev) => {
                    if ev.need_rescan() {
                        p.lost = true;
                    }
                    if !matches!(ev.kind, EventKind::Access(_)) {
                        p.changes.extend(ev.paths);
                    }
                }
                Err(_) => p.lost = true,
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

    /// The paths changed since the last call (created, deleted, renamed or written; duplicates possible), or
    /// `None` when changes may have been missed: the caller should then rescan everything.
    pub fn take_changes(&self) -> Option<Vec<PathBuf>> {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let changes = std::mem::take(&mut p.changes);
        if std::mem::take(&mut p.lost) { None } else { Some(changes) }
    }
}
