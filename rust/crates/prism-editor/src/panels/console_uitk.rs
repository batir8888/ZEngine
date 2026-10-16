//! The Console on UI Toolkit (C++ `ConsoleUITK.cpp`, 259 lines): the log list (`prism_core::log::sync`), level
//! filters, collapse, search, clear, script locations that open the IDE (`EditorApp::open_script`).
//!
//! STUB. To port: `DrawUITKConsole`; C++ members `uitkConsole_`, `consoleSearch_`, `logCache_`, `logVersion_`,
//! `showInfo_`, `showWarn_`, `showError_`, `autoScroll_`, `selectedLog_`.

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    /// The window content (called inside the Console dock window).
    pub fn draw_uitk_console(&mut self) {
        self.placeholder_content("Console");
    }
}
