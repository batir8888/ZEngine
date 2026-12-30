//! Shader editor state and forwarding hooks (implementation in `zengine-editor-graphs`).

use std::sync::Arc;

use zengine_assets::Material;
use zengine_render::shader::{ComputeShaderAsset, ShaderAsset};
use zengine_render::shaders::ShaderLibrary;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {
    /// Parsed shaders when the editor has no renderer (headless runs; the renderer owns the library otherwise).
    pub library: ShaderLibrary,
}

impl EditorApp {
    pub fn shader_test_command(&mut self, c: &str) -> bool {
        (self.extensions.graphs.shader_test_command)(self, c)
    }
    pub fn load_shader_asset(&mut self, r: &str) -> Option<Arc<ShaderAsset>> {
        (self.extensions.graphs.load_shader_asset)(self, r)
    }
    pub fn load_compute_shader_asset(&mut self, r: &str) -> Option<Arc<ComputeShaderAsset>> {
        (self.extensions.graphs.load_compute_shader_asset)(self, r)
    }
    pub fn draw_material_shader_picker(&mut self, m: &mut Material) -> bool {
        (self.extensions.graphs.draw_material_shader_picker)(self, m)
    }
    pub fn create_shader_asset(&mut self, folder: &str, kind: i32) -> String {
        (self.extensions.graphs.create_shader_asset)(self, folder, kind)
    }
    pub fn draw_shader_material_inspector(&mut self, material_ref: &str) -> bool {
        (self.extensions.graphs.draw_shader_material_inspector)(self, material_ref)
    }
    pub fn draw_shader_asset_inspector(&mut self, path: &str) {
        (self.extensions.graphs.draw_shader_asset_inspector)(self, path);
    }
}
