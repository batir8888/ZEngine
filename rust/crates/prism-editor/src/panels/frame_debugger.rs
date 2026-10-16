//! The Frame Debugger (C++ `FrameDebugger.cpp`, 19 lines; its UI is `BuildFrameDebuggerUI` in
//! `diagnostics_uitk`): the draw events of the Game view's frame, drawing the frame up to a selected event. Needs
//! the renderer's event capture (not ported in prism-render yet).
//!
//! STUB. To port: `DrawFrameDebugger`; C++ members `frameDebugEnabled_`, `frameDebugSelected_`. Automation:
//! "frame-debug", `"frame-event:<n>"`.

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {
    pub enabled: bool,
    /// Last event drawn (-1: whole frame).
    pub selected: i32,
}

impl EditorApp {
    pub fn draw_frame_debugger(&mut self) {
        self.dock_window(
            "Frame Debugger",
            Vec2::new(640.0, 420.0),
            |a| &mut a.show.frame_debugger,
            |app| app.placeholder_content("Frame Debugger"),
        );
    }

    /// The window is closed: capture is off.
    pub fn frame_debugger_disabled(&mut self) {
        self.frame_debugger.enabled = false;
    }

    pub fn frame_debugger_test_command(&mut self, c: &str) -> bool {
        if c == "frame-debug" {
            self.show.frame_debugger = true;
            self.frame_debugger.enabled = true;
            self.frame_debugger.selected = -1;
            self.show.game = true;
            self.pending_focus_window = "Game".into();
            return true;
        }
        if let Some(n) = c.strip_prefix("frame-event:") {
            self.frame_debugger.selected = n.trim().parse().unwrap_or(-1);
            return true;
        }
        false
    }
}
