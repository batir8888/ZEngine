//! Dev tools UI Toolkit state and forwarding hooks (implementation in `zengine-editor-tools`).

use crate::app::EditorApp;
use crate::form::Form;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn build_package_manager_ui(&mut self, f: &mut Form<EditorApp>) {
        (crate::hooks::get().tools.build_package_manager_ui)(self, f);
    }
    pub fn build_test_runner_ui(&mut self, f: &mut Form<EditorApp>) {
        (crate::hooks::get().tools.build_test_runner_ui)(self, f);
    }
    pub fn build_version_control_ui(&mut self, f: &mut Form<EditorApp>) {
        (crate::hooks::get().tools.build_version_control_ui)(self, f);
    }
    pub fn build_shortcuts_ui(&mut self, f: &mut Form<EditorApp>) {
        (crate::hooks::get().tools.build_shortcuts_ui)(self, f);
    }
}
