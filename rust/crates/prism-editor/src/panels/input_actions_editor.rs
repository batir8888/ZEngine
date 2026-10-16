//! Input Actions assets in the Inspector (C++ `InputActionsEditor.cpp`, 248 lines): maps, actions, bindings,
//! creating `.inputactions` assets.
//!
//! STUB. To port: `CreateInputActionsAsset`, `DrawInputActionsInspector`; C++ members `inputActionsPath_`,
//! `inputActions_`, `inputMap_`, `inputAction_`.

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

/// Entry points other modules call (Project window, Inspector).
impl EditorApp {
    /// A new `.inputactions` asset: its path (empty: failed).
    pub fn create_input_actions_asset(&mut self, _folder: &str) -> String {
        String::new()
    }

    /// The inspector of an Input Actions asset (immediate-mode items).
    pub fn draw_input_actions_inspector(&mut self, _path: &str) {}
}
