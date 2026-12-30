//! The Frame Debugger (C++ `FrameDebugger.cpp`, FR-GFX-13): the Game view's frame as a list of passes and draws with
//! their state; selecting an event renders the frame only up to it. The content is `build_frame_debugger_ui` in
//! `diagnostics_uitk`; the Game view turns the renderer's capture on while it renders (`scene_view`).

use zengine_math::Vec2;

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
            Vec2::new(760.0, 460.0),
            |a| &mut a.show.frame_debugger,
            |app| app.toolkit_window("Frame Debugger", |f, app| app.build_frame_debugger_ui(f), None, 0.0, 0.0),
        );
    }

    /// The window is closed: capture is off.
    pub fn frame_debugger_disabled(&mut self) {
        self.tools.frame_debugger.enabled = false;
    }

    /// Automation: "frame-debug" (window open, capture on, Game view focused), `"frame-event:<n>"`.
    pub fn frame_debugger_test_command(&mut self, c: &str) -> bool {
        if c == "frame-debug" {
            self.show.frame_debugger = true;
            self.tools.frame_debugger.enabled = true;
            self.tools.frame_debugger.selected = -1;
            self.show.game = true;
            self.pending_focus_window = "Game".into();
            return true;
        }
        if let Some(n) = c.strip_prefix("frame-event:") {
            // C++ atoi: a leading integer, else 0.
            let digits: String = n
                .trim()
                .chars()
                .enumerate()
                .take_while(|(i, ch)| ch.is_ascii_digit() || (*i == 0 && *ch == '-'))
                .map(|x| x.1)
                .collect();
            self.tools.frame_debugger.selected = digits.parse().unwrap_or(0);
            return true;
        }
        false
    }
}
