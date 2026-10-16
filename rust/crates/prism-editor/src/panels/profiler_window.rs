//! The Profiler window (C++ `ProfilerWindow.cpp`, 20 lines; its UI is `BuildProfilerUI` in `diagnostics_uitk`):
//! frame time history and the tracks of `prism_platform::Profiler`, pause (`EditorApp::profiler_paused`).
//!
//! STUB. To port: `DrawProfiler`.

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_profiler(&mut self) {
        self.dock_window(
            "Profiler",
            Vec2::default(),
            |a| &mut a.show.profiler,
            |app| app.placeholder_content("Profiler"),
        );
    }
}
