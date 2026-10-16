//! Shader assets in the editor (C++ `ShaderEditor.cpp`, 313 lines): creating `.shader` / compute assets, the
//! material's shader picker and properties, the shader asset inspector (errors, properties).
//!
//! STUB. To port: `CreateShaderAsset`, `DrawMaterialShaderPicker`, `DrawShaderMaterialInspector`,
//! `DrawShaderAssetInspector`. Automation command `"create-shader:<kind>"` (0 unlit, 1 lit, 2 compute).

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn shader_test_command(&mut self, _c: &str) -> bool {
        false
    }
}

/// Entry points other modules call (Project window, Inspector).
impl EditorApp {
    /// A new `.shader` / `.compute` asset (kind: 0 unlit, 1 lit, 2 compute): its path (empty: failed).
    pub fn create_shader_asset(&mut self, _folder: &str, _kind: i32) -> String {
        String::new()
    }

    /// The material's shader picker and shader properties (immediate-mode items): true when something changed.
    pub fn draw_shader_material_inspector(&mut self, _material_ref: &str) -> bool {
        false
    }

    /// The inspector of a shader asset (immediate-mode items).
    pub fn draw_shader_asset_inspector(&mut self, _path: &str) {}
}
