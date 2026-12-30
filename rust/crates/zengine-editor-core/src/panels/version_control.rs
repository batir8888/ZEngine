//! Version control (C++ `VersionControl.cpp`, 170 lines; FR-COL-02): the provider (`zengine_project::VcsProvider`,
//! Git built in), status refresh on a background thread, badges in the Project window, commit / revert / diff /
//! history / locks, the Version Control window (its content is `build_version_control_ui` in `dev_tools_uitk`) and
//! the revert confirmation. The mode is saved in ProjectSettings/VersionControl.json.
//!
//! Automation: "vcs-mode:`<name>`", "vcs-init", "vcs-refresh", "vcs-revert-request:`<path>`", "vcs-select-all",
//! "vcs-diff:`<path>`", "vcs-commit:`<message>`".

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use zengine_core::Json;
use zengine_math::Vec2;
use zengine_project::vcs;
use zengine_project::{VcsCommit, VcsFile, VcsProvider, VcsResult, VcsState};

use crate::app::EditorApp;
use crate::gui;
use crate::imtk::ui;

/// A status read on the background thread.
#[derive(Clone, Debug, Default)]
pub struct VcsSnapshot {
    pub available: bool,
    pub is_repo: bool,
    pub branch: String,
    pub files: Vec<VcsFile>,
}

/// C++ `VcsUi` (`vcs_`).
pub struct State {
    pub loaded: bool,
    pub available: bool,
    pub is_repo: bool,
    pub locks_supported: bool,
    /// "None" or a provider name.
    pub mode: String,
    pub branch: String,
    pub files: Vec<VcsFile>,
    /// Path (files and folders) -> state.
    pub badges: HashMap<String, VcsState>,
    /// Path -> owner.
    pub locks: BTreeMap<String, String>,
    /// Bumped when badges or locks change.
    pub badge_version: u64,
    pub selected: Vec<String>,
    /// Files waiting for the revert confirmation.
    pub confirm_revert: Vec<String>,
    pub op_touched: Vec<String>,
    /// The status refresh running in the background.
    pub status: Option<Receiver<VcsSnapshot>>,
    /// The operation running in the background.
    pub op: Option<Receiver<VcsResult>>,
    pub op_label: String,
    pub output: String,
    pub diff_path: String,
    pub diff: String,
    pub history_path: String,
    pub history: Vec<VcsCommit>,
    pub message: String,
    pub next_refresh: f64,
    /// Tab to select in the window (-1: none).
    pub tab: i32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            loaded: false,
            available: true,
            is_repo: false,
            locks_supported: false,
            mode: "None".into(),
            branch: String::new(),
            files: Vec::new(),
            badges: HashMap::new(),
            locks: BTreeMap::new(),
            badge_version: 0,
            selected: Vec::new(),
            confirm_revert: Vec::new(),
            op_touched: Vec::new(),
            status: None,
            op: None,
            op_label: String::new(),
            output: String::new(),
            diff_path: String::new(),
            diff: String::new(),
            history_path: String::new(),
            history: Vec::new(),
            message: String::new(),
            next_refresh: 0.0,
            tab: -1,
        }
    }
}

/// The result of a background job once it finished (`None`: still running or nothing running).
fn poll<T>(rx: &mut Option<Receiver<T>>) -> Option<T> {
    let r = rx.as_ref()?.try_recv();
    match r {
        Ok(v) => {
            *rx = None;
            Some(v)
        }
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => {
            *rx = None;
            None
        }
    }
}

fn spawn<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(job());
    });
    rx
}

impl EditorApp {
    fn vcs_root(&self) -> PathBuf {
        self.db().project_root().to_path_buf()
    }

    fn vcs_settings_path(&self) -> PathBuf {
        self.vcs_root().join("ProjectSettings").join("VersionControl.json")
    }

    /// The provider of the selected mode (None when version control is off).
    pub fn vcs_active(&self) -> Option<Arc<dyn VcsProvider>> {
        if self.tools.version_control.mode == "None" { None } else { vcs::find(&self.tools.version_control.mode) }
    }

    pub fn load_vcs_settings(&mut self) {
        let root = self.vcs_root();
        self.tools.version_control.mode = "None".into();
        if let Ok(text) = zengine_core::files::read_text_file(self.vcs_settings_path()) {
            if let Ok(j) = serde_json::from_str::<Json>(&text)
                && j.is_object()
            {
                self.tools.version_control.mode = j.get("mode").and_then(Json::as_str).unwrap_or("None").to_string();
            }
        } else if let Some(git) = vcs::find("Git")
            && git.available()
            && git.is_repository(&root)
        {
            // A project inside a Git work tree uses Git until told otherwise.
            self.tools.version_control.mode = "Git".into();
        }
        self.tools.version_control.loaded = true;
        self.tools.version_control.next_refresh = 0.0;
    }

    pub fn save_vcs_settings(&self) {
        if self.ephemeral {
            return;
        }
        let j = serde_json::json!({"mode": self.tools.version_control.mode, "serialization": "ForceText", "metaFiles": "Visible"});
        let p = self.vcs_settings_path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = zengine_core::files::write_text_file(&p, &(crate::json_dump(&j, 2) + "\n"));
    }

    pub fn vcs_refresh(&mut self) {
        self.tools.version_control.next_refresh = 0.0;
    }

    /// Runs a provider operation in the background (one at a time); `touched`: the files it changes on disk.
    pub fn vcs_run(
        &mut self,
        label: &str,
        op: impl FnOnce(&dyn VcsProvider, &Path) -> VcsResult + Send + 'static,
        touched: Vec<String>,
    ) {
        let Some(p) = self.vcs_active() else { return };
        if self.tools.version_control.op.is_some() {
            return;
        }
        let root = self.vcs_root();
        self.tools.version_control.op_label = label.to_string();
        self.tools.version_control.op_touched = touched;
        self.tools.version_control.op = Some(spawn(move || op(p.as_ref(), &root)));
    }

    /// Asks before discarding local changes (the confirmation is a modal).
    pub fn vcs_request_revert(&mut self, paths: &[String]) {
        if paths.is_empty() {
            return;
        }
        self.tools.version_control.confirm_revert = vcs::with_meta_files(&self.vcs_root(), paths);
    }

    pub fn vcs_confirm_revert(&mut self) {
        let files = std::mem::take(&mut self.tools.version_control.confirm_revert);
        let f2 = files.clone();
        self.vcs_run("Revert", move |p, root| p.revert(root, &f2), files);
    }

    /// Background status refresh and finished operations (every frame).
    pub fn vcs_tick(&mut self) {
        if !self.tools.version_control.loaded {
            self.load_vcs_settings();
        }
        let p = self.vcs_active();
        // Finished operation: report, reload what it changed on disk, refresh the status.
        if let Some(r) = poll(&mut self.tools.version_control.op) {
            let label = self.tools.version_control.op_label.clone();
            self.tools.version_control.output =
                format!("{label}{}{}", if r.ok { ": done\n" } else { ": failed\n" }, r.output);
            self.set_status(&format!("{label}{}", if r.ok { " finished" } else { " failed (see Version Control)" }), 0);
            if r.ok && (label == "Revert" || label == "Pull") {
                self.db().refresh();
                let scene_path = self.scene().path.clone();
                let touched = label == "Pull" || self.tools.version_control.op_touched.contains(&scene_path);
                if !scene_path.is_empty() && touched && self.editing() && !self.stage.active {
                    self.engine.clear_scene_dirty(); // the user confirmed losing the changes
                    self.request_open_scene(&scene_path);
                }
            }
            self.tools.version_control.history.clear();
            self.tools.version_control.next_refresh = 0.0;
        }
        let Some(p) = p else {
            let st = &mut self.tools.version_control;
            st.files.clear();
            if !st.badges.is_empty() {
                st.badges.clear();
                st.badge_version += 1;
            }
            return;
        };
        let st = &mut self.tools.version_control;
        if let Some(s) = poll(&mut st.status) {
            st.is_repo = s.is_repo;
            st.available = s.available;
            st.branch = s.branch;
            st.files = s.files;
            let mut badges = HashMap::new();
            for f in &st.files {
                badges.insert(f.path.clone(), f.state);
                // Folders show that something inside changed.
                for (k, _) in f.path.match_indices('/') {
                    badges.entry(f.path[..k].to_string()).or_insert(VcsState::Modified);
                }
            }
            if badges != st.badges {
                st.badges = badges;
                st.badge_version += 1;
            }
            if !st.diff_path.is_empty() && !st.badges.contains_key(&st.diff_path) {
                st.diff_path.clear();
                st.diff.clear();
            }
            let badges = &st.badges;
            st.selected.retain(|s| badges.contains_key(s));
        }
        let now = gui::get_time();
        if st.status.is_none() && st.op.is_none() && now >= st.next_refresh {
            st.next_refresh = now + if self.show.vcs { 4.0 } else { 10.0 };
            let root = self.vcs_root();
            self.tools.version_control.status = Some(spawn(move || {
                let mut s = VcsSnapshot { available: p.available(), ..Default::default() };
                if !s.available {
                    return s;
                }
                s.is_repo = p.is_repository(&root);
                if s.is_repo
                    && let Some(st) = p.status(&root)
                {
                    s.branch = st.branch;
                    s.files = st.files;
                }
                s
            }));
        }
    }

    /// Refreshes the lock list (the window's Refresh button).
    pub fn vcs_refresh_locks(&mut self) {
        let Some(p) = self.vcs_active() else { return };
        let root = self.vcs_root();
        if p.supports_locking(&root) {
            let st = &mut self.tools.version_control;
            st.locks_supported = true;
            st.locks.clear();
            if let Some(locks) = p.locks(&root) {
                for l in locks {
                    st.locks.insert(l.path, l.locked_by);
                }
            }
            st.badge_version += 1;
        }
    }

    pub fn draw_version_control(&mut self) {
        self.dock_window(
            "Version Control",
            Vec2::new(760.0, 520.0),
            |a| &mut a.show.vcs,
            |app| app.toolkit_window("Version Control", |f, app| app.build_version_control_ui(f), None, 0.0, 0.0),
        );
    }

    /// The revert confirmation (a modal while files wait for it).
    pub fn draw_vcs_popups(&mut self) {
        if !self.tools.version_control.confirm_revert.is_empty() {
            self.toolkit_modal("Revert Changes##vcs", Vec2::new(520.0, 0.0), |f, app| app.build_vcs_revert_ui(f));
        }
    }

    pub fn vcs_test_command(&mut self, c: &str) -> bool {
        if let Some(m) = c.strip_prefix("vcs-mode:") {
            self.tools.version_control.loaded = true;
            self.tools.version_control.mode = m.to_string();
            self.show.vcs = true;
            self.vcs_refresh();
        } else if c == "vcs-init" {
            self.vcs_run("Init", |p, r| p.init(r), Vec::new());
        } else if c == "vcs-refresh" {
            self.vcs_refresh();
        } else if let Some(p) = c.strip_prefix("vcs-revert-request:") {
            // Opens the confirmation only.
            self.vcs_request_revert(&[p.to_string()]);
        } else if c == "vcs-select-all" {
            self.tools.version_control.selected =
                self.tools.version_control.files.iter().map(|f| f.path.clone()).collect();
        } else if let Some(p) = c.strip_prefix("vcs-diff:") {
            self.tools.version_control.diff_path = p.to_string();
            if let Some(pr) = self.vcs_active() {
                self.tools.version_control.diff = pr.diff(&self.vcs_root(), p).output;
            }
        } else if let Some(msg) = c.strip_prefix("vcs-commit:") {
            // Commits every changed file.
            let all: Vec<String> = self.tools.version_control.files.iter().map(|f| f.path.clone()).collect();
            let msg = msg.to_string();
            self.vcs_run("Commit", move |p, r| p.commit(r, &all, &msg), Vec::new());
        } else {
            return false;
        }
        true
    }
}

/// Entry points other modules call (Project window, Inspector).
impl EditorApp {
    /// The version control state of an asset (files and folders), if known.
    pub fn vcs_state_of(&self, path: &str) -> Option<VcsState> {
        self.tools.version_control.badges.get(path).copied()
    }

    /// The asset's version control line in the Inspector (immediate-mode items).
    pub fn draw_vcs_asset_info(&mut self, path: &str) {
        let Some(p) = self.vcs_active() else { return };
        if !self.tools.version_control.is_repo {
            return;
        }
        let s = self.vcs_state_of(path);
        let lock = self.tools.version_control.locks.get(path).cloned();
        ui::text_disabled(&format!(
            "{}: {}{}",
            p.name(),
            s.map_or("Unchanged", |s| s.name()),
            lock.as_ref().map(|l| format!(", locked by {l}")).unwrap_or_default()
        ));
        ui::begin_disabled(self.tools.version_control.op.is_some());
        if s.is_some_and(|s| s != VcsState::Untracked) {
            ui::same_line();
            if ui::small_button("Revert##vcsasset") {
                self.vcs_request_revert(&[path.to_string()]);
            }
        }
        ui::same_line();
        if ui::small_button("History##vcsasset") {
            self.show.vcs = true;
            self.tools.version_control.tab = 1;
            self.tools.version_control.history_path = path.to_string();
            self.tools.version_control.history.clear();
            self.pending_focus_window = "Version Control".into();
        }
        if self.tools.version_control.locks_supported {
            ui::same_line();
            let locked = lock.is_some();
            if ui::small_button(if locked { "Unlock##vcsasset" } else { "Lock##vcsasset" }) {
                let files = vcs::with_meta_files(&self.vcs_root(), &[path.to_string()]);
                self.vcs_run(
                    if locked { "Unlock" } else { "Lock" },
                    move |pr, root| pr.lock(root, &files, !locked),
                    Vec::new(),
                );
            }
        }
        ui::end_disabled();
    }
}
