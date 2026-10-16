//! UI Toolkit sample windows (C++ `UIToolkitWindows.cpp`, 122 lines): a gallery of the toolkit's controls.
//!
//! STUB. To port: `DrawUIToolkitSamples`; C++ member `uitkSamples_` (a `UiHost`).

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_ui_toolkit_samples(&mut self) {
        self.dock_window(
            "UI Toolkit Samples",
            Vec2::new(600.0, 500.0),
            |a| &mut a.show.uitk_samples,
            |app| app.placeholder_content("UI Toolkit Samples"),
        );
    }
}
