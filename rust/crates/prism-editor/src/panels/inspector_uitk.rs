//! The Inspector's content on UI Toolkit (C++ `InspectorUITK.cpp`, 634 lines): the selected object's header
//! (name, tag, layer, static flags via `EditorApp::draw_static_flags`), its components (built-in component
//! properties, scripts, managed inspectors), Add Component, prefab overrides, the asset inspector and the property
//! filter.
//!
//! STUB. To port: `DrawUITKInspector`, `BuildUITKInspector`, `InspectorSignature`, `ApplyInspectorFilter`,
//! `AssetTypeForPicker`; C++ members `uitkInspector_`, `uitkInspectorSig_`, `uitkFolds_`, `uitkComponentMenu_`,
//! `uitkAddComponent_`, `inspectorFilter_`.

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    /// The window content (called inside the Inspector dock window).
    pub fn draw_uitk_inspector(&mut self) {
        self.placeholder_content("Inspector");
    }
}
