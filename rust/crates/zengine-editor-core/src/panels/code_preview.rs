//! Code preview forwarding hook (implementation in `zengine-editor-tools`).

use zengine_assets::{AssetRecord, AssetType};

use crate::app::EditorApp;

pub fn has_preview(rec: &AssetRecord) -> bool {
    let graph = rec.path.ends_with(".shadergraph") || rec.path.ends_with(".shadersubgraph");
    match rec.asset_type {
        AssetType::Script
        | AssetType::ComputeShader
        | AssetType::Text
        | AssetType::StyleSheet
        | AssetType::VisualTreeAsset => true,
        AssetType::Shader => !graph,
        _ => false,
    }
}

impl EditorApp {
    pub fn draw_code_preview(&mut self, rec: &AssetRecord) {
        (crate::hooks::get().tools.draw_code_preview)(self, rec);
    }
}
