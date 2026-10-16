//! The Profiler window (C++ `ProfilerWindow.cpp`, 20 lines; its UI is `build_profiler_ui` in `diagnostics_uitk`):
//! frame time history and the tracks of `prism_platform::Profiler`, pause (`EditorApp::profiler_paused`).

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_profiler(&mut self) {
        self.dock_window(
            "Profiler",
            Vec2::new(560.0, 380.0),
            |a| &mut a.show.profiler,
            |app| app.toolkit_window("Profiler", |f, app| app.build_profiler_ui(f), None, 0.0, 0.0),
        );
    }
}
