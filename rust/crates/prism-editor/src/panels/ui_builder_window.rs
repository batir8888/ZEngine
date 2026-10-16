//! The UI Builder (C++ `UIBuilderWindow.cpp`, 600 lines): editing UXML documents visually (hierarchy, canvas,
//! inspector of attributes and inline styles, USS), saving.
//!
//! STUB. To port: `OpenUIBuilder`, `CreateUIDocumentAsset`, `SaveUIBuilder`, `DrawUIBuilder`,
//! `UIBuilderTestCommand`; C++ member `uiBuilder_` (a `UiHost`).

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_ui_builder(&mut self) {
        self.dock_window(
            "UI Builder",
            Vec2::new(900.0, 600.0),
            |a| &mut a.show.ui_builder,
            |app| app.placeholder_content("UI Builder"),
        );
    }

    pub fn open_ui_builder(&mut self, _uxml_path: &str) {
        self.show.ui_builder = true;
    }

    pub fn ui_builder_test_command(&mut self, _c: &str) -> bool {
        false
    }
}

/// Entry points other modules call (Project window).
impl EditorApp {
    /// A UXML document asset: the new asset's path (empty: failed).
    pub fn create_ui_document_asset(&mut self, _folder: &str) -> String {
        String::new()
    }
}
