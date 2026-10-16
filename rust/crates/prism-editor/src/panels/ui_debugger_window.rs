//! The UI Toolkit Debugger (C++ `UIDebuggerWindow.cpp`, 357 lines): pick an element in any panel
//! (`host::set_pick_mode`, `host::set_on_pick`), its hierarchy, computed styles, matched rules, layout; outline via
//! `host::set_highlight`.
//!
//! STUB. To port: `DrawUIToolkitDebugger`; C++ member `uitkDebugger_` (a `UiHost`).

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_ui_toolkit_debugger(&mut self) {
        self.dock_window(
            "UI Toolkit Debugger",
            Vec2::new(700.0, 500.0),
            |a| &mut a.show.uitk_debugger,
            |app| app.placeholder_content("UI Toolkit Debugger"),
        );
    }
}
