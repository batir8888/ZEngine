//! The Lighting window (C++ `LightingWindow.cpp`): ambient light, sky and fog of the open scene
//! (`Scene::settings`). Its content is `build_lighting_ui` in `settings_uitk`.

use zengine_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_lighting(&mut self) {
        self.dock_window(
            "Lighting",
            Vec2::new(380.0, 460.0),
            |a| &mut a.show.lighting,
            |app| app.toolkit_window("Lighting", |f, app| app.build_lighting_ui(f), None, 0.0, 0.0),
        );
    }
}
