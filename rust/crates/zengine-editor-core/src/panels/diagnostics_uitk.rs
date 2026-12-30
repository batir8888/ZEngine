//! Diagnostics UI Toolkit state and forwarding hooks (implementation in `zengine-editor-tools`).

use crate::app::EditorApp;
use crate::form::Form;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn build_profiler_ui(&mut self, f: &mut Form<EditorApp>) {
        (self.extensions.tools.build_profiler_ui)(self, f);
    }
    pub fn build_frame_debugger_ui(&mut self, f: &mut Form<EditorApp>) {
        (self.extensions.tools.build_frame_debugger_ui)(self, f);
    }
}
