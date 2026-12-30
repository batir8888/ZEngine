//! The Package Manager window (C++ `PackageManagerWindow.cpp`, 52 lines; FR-PKG-03; its UI is
//! `build_package_manager_ui` in `dev_tools_uitk`): resolution in the background (`zengine_project::PackageManager`),
//! add (folder, archive, Git URL, name), remove, undo.
//!
//! The engine owns the manager (`Engine::packages`); a background resolve takes it out of the engine and hands it
//! back when done (the window shows "Resolving..." meanwhile, as C++ did).
//!
//! Automation: `"pkg-add:<name>=<spec>"`, "pkg-remove:`<name>`", "pkg-select:`<name>`", "pkg-filter:<0..3>".

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use zengine_core::log_error;
use zengine_math::Vec2;
use zengine_project::PackageManager;

use crate::app::EditorApp;

/// C++ `PackagesUi` (`pkg_`).
#[derive(Default)]
pub struct State {
    /// 0 In Project, 1 ZEngine Registry, 2 Updates, 3 My Packages.
    pub filter: i32,
    /// 0 none, 1 archive, 2 Git URL, 3 by name.
    pub add_mode: i32,
    pub search: String,
    pub add_spec: String,
    pub add_name: String,
    pub selected: String,
    pub version_for: String,
    pub version: String,
    pub pending_archive: String,
    pub show_changelog: bool,
    pub errors: Vec<String>,
    /// A resolve running in the background: (success, errors, the manager).
    pub resolving: Option<Receiver<(bool, Vec<String>, PackageManager)>>,
}

impl EditorApp {
    /// Resolves the manifest in the background (C++ `PackagesResolveAsync`).
    pub fn packages_resolve_async(&mut self) {
        if self.tools.package_manager_window.resolving.is_some() {
            return;
        }
        let mut pm = std::mem::take(&mut *self.engine.packages().borrow_mut());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut errors = Vec::new();
            let ok = pm.resolve(&mut errors);
            let _ = tx.send((ok, errors, pm));
        });
        self.tools.package_manager_window.resolving = Some(rx);
    }

    /// A resolve is running.
    pub fn packages_busy(&self) -> bool {
        self.tools.package_manager_window.resolving.is_some()
    }

    /// A finished background resolve is applied (every frame).
    pub fn packages_tick(&mut self) {
        let Some(rx) = self.tools.package_manager_window.resolving.as_ref() else { return };
        let (ok, errors, pm) = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.tools.package_manager_window.resolving = None;
                return;
            }
        };
        self.tools.package_manager_window.resolving = None;
        let mounts = pm.mounts();
        *self.engine.packages().borrow_mut() = pm;
        self.tools.package_manager_window.errors = errors.clone();
        if ok {
            let mut db = self.db();
            db.set_package_mounts(mounts);
            db.refresh(); // the script watcher notices package scripts and recompiles
            drop(db);
            self.set_status("Packages resolved", 0);
        } else {
            self.set_status("Package resolution failed (see Package Manager)", 2);
            for e in errors {
                log_error!("Packages: {e}");
            }
        }
    }

    /// Waits for a background resolve and applies it (tests, batch use).
    pub fn packages_wait(&mut self) {
        while self.packages_busy() {
            self.packages_tick();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    pub fn draw_package_manager(&mut self) {
        self.dock_window(
            "Package Manager",
            Vec2::new(900.0, 560.0),
            |a| &mut a.show.packages,
            |app| app.toolkit_window("Package Manager", |f, app| app.build_package_manager_ui(f), None, 0.0, 0.0),
        );
    }

    pub fn packages_test_command(&mut self, c: &str) -> bool {
        if let Some(a) = c.strip_prefix("pkg-add:") {
            if let Some((name, spec)) = a.split_once('=') {
                // The manager is away while a resolve runs.
                self.packages_wait();
                self.engine.packages().borrow_mut().add_dependency(name, spec);
                self.packages_resolve_async();
            }
        } else if let Some(name) = c.strip_prefix("pkg-remove:") {
            self.packages_wait();
            self.engine.packages().borrow_mut().remove_dependency(name);
            self.packages_resolve_async();
        } else if let Some(name) = c.strip_prefix("pkg-select:") {
            self.show.packages = true;
            self.tools.package_manager_window.selected = name.to_string();
        } else if let Some(n) = c.strip_prefix("pkg-filter:") {
            self.show.packages = true;
            self.tools.package_manager_window.filter = n.trim().parse().unwrap_or(0);
        } else {
            return false;
        }
        true
    }
}
