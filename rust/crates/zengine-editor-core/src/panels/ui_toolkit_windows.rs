//! UI Toolkit sample window state and forwarding hooks (implementation in `zengine-editor-tools`).

use crate::app::EditorApp;
use crate::host::UiHost;

#[derive(Default)]
pub struct State {
    pub host: Option<UiHost>,
}

impl EditorApp {
    pub fn draw_ui_toolkit_samples(&mut self) {
        (crate::hooks::get().tools.draw_ui_toolkit_samples)(self);
    }
}
