//! UI Toolkit Debugger window state and forwarding hooks (implementation in `zengine-editor-tools`).

use std::any::Any;

use crate::app::EditorApp;
use crate::host::UiHost;

#[derive(Default)]
pub struct State {
    pub host: Option<UiHost>,
    /// Type-erased `Rc<RefCell<DebuggerState>>` owned by `zengine-editor-tools`.
    pub inner: Option<Box<dyn Any>>,
}

impl EditorApp {
    pub fn draw_ui_toolkit_debugger(&mut self) {
        (crate::hooks::get().tools.draw_ui_toolkit_debugger)(self);
    }
}
