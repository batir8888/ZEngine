//! UI Builder window state and forwarding hooks (implementation in `zengine-editor-tools`).

use std::any::Any;

use crate::app::EditorApp;
use crate::host::UiHost;

#[derive(Default)]
pub struct State {
    pub host: Option<UiHost>,
    /// Type-erased `Rc<RefCell<BuilderState>>` owned by `zengine-editor-tools`.
    pub inner: Option<Box<dyn Any>>,
}

impl EditorApp {
    pub fn draw_ui_builder(&mut self) {
        (crate::hooks::get().tools.draw_ui_builder)(self);
    }
    pub fn open_ui_builder(&mut self, uxml_path: &str) {
        (crate::hooks::get().tools.open_ui_builder)(self, uxml_path);
    }
    pub fn save_ui_builder(&mut self) {
        (crate::hooks::get().tools.save_ui_builder)(self);
    }
    pub fn apply_ui_builder_style_sheet(&mut self) {
        (crate::hooks::get().tools.apply_ui_builder_style_sheet)(self);
    }
    pub fn ui_builder_test_command(&mut self, c: &str) -> bool {
        (crate::hooks::get().tools.ui_builder_test_command)(self, c)
    }
    pub fn create_ui_document_asset(&mut self, folder: &str) -> String {
        (crate::hooks::get().tools.create_ui_document_asset)(self, folder)
    }
}
