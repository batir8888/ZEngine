//! The Lighting window (C++ `LightingWindow.cpp`, 19 lines; its UI is `BuildLightingUI` in `settings_uitk`):
//! ambient, sky, fog of the open scene (`Scene::settings`).
//!
//! STUB. To port: `DrawLighting`.

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_lighting(&mut self) {
        self.dock_window(
            "Lighting",
            Vec2::new(420.0, 480.0),
            |a| &mut a.show.lighting,
            |app| app.placeholder_content("Lighting"),
        );
    }
}
