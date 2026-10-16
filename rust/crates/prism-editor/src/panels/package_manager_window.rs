//! The Package Manager window (C++ `PackageManagerWindow.cpp`, 52 lines; its UI is `BuildPackageManagerUI` in
//! `dev_tools_uitk`): asynchronous resolve (`prism_project::PackageManager`), add (archive, git, name), remove.
//!
//! STUB. To port: `PackagesResolveAsync`, `PackagesTick`, `DrawPackageManager`; C++ member `pkg_` (PackagesUi:
//! this module's `State`). Automation: `"pkg-add:<name>=<spec>"`, "pkg-remove:", "pkg-select:", "pkg-filter:".

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    /// A finished background resolve is applied (every frame).
    pub fn packages_tick(&mut self) {}

    pub fn draw_package_manager(&mut self) {
        self.dock_window(
            "Package Manager",
            Vec2::new(720.0, 480.0),
            |a| &mut a.show.packages,
            |app| app.placeholder_content("Package Manager"),
        );
    }

    pub fn packages_test_command(&mut self, _c: &str) -> bool {
        false
    }
}
