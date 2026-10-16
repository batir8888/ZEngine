//! The Frame Debugger (C++ `FrameDebugger.cpp`; its C++ UI is `BuildFrameDebuggerUI` in `diagnostics_uitk`): the
//! Game view's frame as a list of passes and draws, drawing the frame up to a selected event.
//!
//! The renderer's event capture is not ported in prism-render (see docs/rust-port.md, Known gaps): the window is a
//! minimal one that keeps the C++ enable / select state and its automation ("frame-debug", `"frame-event:<n>"`)
//! and says that capture is not available; the Game view is rendered whole.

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
            Vec2::new(760.0, 460.0),
            |a| &mut a.show.frame_debugger,
            |app| {
                app.toolkit_window(
                    "Frame Debugger",
                    |f, _| {
                        f.begin_toolbar();
                        let enable = f.btn(
                            "Enable",
                            |a| {
                                a.frame_debugger.enabled = true;
                                a.frame_debugger.selected = -1;
                                a.show.game = true;
                                a.pending_focus_window = "Game".into();
                            },
                            "",
                        );
                        f.show_if(enable, |a| !a.frame_debugger.enabled);
                        let disable = f.btn("Disable", |a| a.frame_debugger.enabled = false, "");
                        f.show_if(disable, |a| a.frame_debugger.enabled);
                        f.end();
                        f.begin_box("ed-window");
                        f.note(
                            "Frame capture is not available yet: the renderer's draw event capture is not ported. \
                             PIX / RenderDoc captures show the Game view's passes.",
                        );
                        let state = f.dyn_text(
                            |a| {
                                let st = &a.frame_debugger;
                                let shown = if st.selected < 0 {
                                    "whole frame".to_string()
                                } else {
                                    format!("event {}", st.selected)
                                };
                                format!("Capture {} ({shown})", if st.enabled { "requested" } else { "off" })
                            },
                            "ed-note",
                        );
                        f.show_if(state, |a| a.frame_debugger.enabled);
                        f.end();
                    },
                    None,
                    0.0,
                    0.0,
                )
            },
        );
    }

    /// The window is closed: capture is off.
    pub fn frame_debugger_disabled(&mut self) {
        self.frame_debugger.enabled = false;
    }

    /// Automation: "frame-debug" (window open, capture on, Game view focused), `"frame-event:<n>"`.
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
            // C++ atoi: a leading integer, else 0.
            let digits: String = n
                .trim()
                .chars()
                .enumerate()
                .take_while(|(i, ch)| ch.is_ascii_digit() || (*i == 0 && *ch == '-'))
                .map(|x| x.1)
                .collect();
            self.frame_debugger.selected = digits.parse().unwrap_or(0);
            return true;
        }
        false
    }
}
