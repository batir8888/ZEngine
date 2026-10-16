//! Version control (C++ `VersionControl.cpp`, 170 lines): the provider (`prism_project::VcsProvider`, git), status
//! refresh on a background thread, badges in the Project window, commit / revert / diff / history / locks, the
//! Version Control window and its confirmation popups.
//!
//! STUB. To port: `VcsActive`, `LoadVcsSettings`, `SaveVcsSettings`, `VcsRefresh`, `VcsTick`, `VcsRun`,
//! `VcsRequestRevert`, `VcsConfirmRevert`, `VcsStateOf`, `DrawVcsAssetInfo`, `DrawVcsPopups`, `DrawVersionControl`;
//! C++ member `vcs_` (VcsUi: this module's `State`). Automation: "vcs-mode:", "vcs-init", "vcs-refresh",
//! "vcs-revert-request:", "vcs-select-all", "vcs-diff:", "vcs-commit:".

use prism_math::Vec2;

use crate::app::EditorApp;
use prism_project::VcsState;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    /// Background status refresh and finished operations (every frame).
    pub fn vcs_tick(&mut self) {}

    pub fn draw_version_control(&mut self) {
        self.dock_window(
            "Version Control",
            Vec2::new(560.0, 420.0),
            |a| &mut a.show.vcs,
            |app| app.placeholder_content("Version Control"),
        );
    }

    pub fn draw_vcs_popups(&mut self) {}

    pub fn vcs_test_command(&mut self, _c: &str) -> bool {
        false
    }
}

/// Entry points other modules call (Project window, Inspector).
impl EditorApp {
    /// The version control state of an asset (files and folders), if known.
    pub fn vcs_state_of(&self, _path: &str) -> Option<VcsState> {
        None
    }

    /// The asset's version control line in the Inspector (immediate-mode items).
    pub fn draw_vcs_asset_info(&mut self, _path: &str) {}
}
